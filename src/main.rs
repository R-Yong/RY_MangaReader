// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use ffmpeg_the_third as ffmpeg;
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::fs::File;
use std::hash::Hasher;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{
    AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering as AtomicOrdering, Ordering::SeqCst,
};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

mod document;
mod document_view;
mod formats;
mod image_filter;
mod reader_layout;

use image_filter::{FilterAlgo, FilterBasis, FilterSettings};

/// 圖片副檔名。實際解碼依檔頭判斷（`formats::sniff`），副檔名只用來決定清單裡哪些檔案算圖片。
const IMAGE_EXTS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "bmp", "webp", "tif", "tiff", "psd", "psb", "avif", "jxl", "clip",
    "svg", "svgz",
];
const VIDEO_EXTS: &[&str] = &[
    "webm", "flv", "mpg", "mpeg", "mkv", "avi", "wmv", "rmvb", "mp4", "mov",
];
const ARCHIVE_EXTS: &[&str] = &["zip", "cbz", "rar", "cbr", "7z", "cb7"];
const PDF_MAX_PAGES: usize = 20_000;
/// 超過這個邊長的圖片會先縮小再上傳到 GPU（避免超出貼圖上限）
const MAX_TEXTURE_SIDE: u32 = 4096;
// 長條圖分塊顯示時，單頁最多保留的像素數（約 128 MiB 的 RGBA）；超過就等比縮小。
// 單張貼圖仍不超過 MAX_TEXTURE_SIDE，這個上限只決定整頁總共保留多少解析度。
const MAX_TILED_PIXELS: u64 = 32_000_000;
/// 目前頁面前後各保留幾頁的貼圖快取
const CACHE_RADIUS: usize = 3;
/// 頁面貼圖的記憶體預算（位元組）。超過時從離目前頁面最遠的開始丟，避免一堆大圖 / 大型動畫把記憶體吃光
const MAX_CACHE_BYTES: usize = 768 << 20;
/// 縮圖等待佇列最多放幾個工作（只留最新要求的，也就是畫面上現在看得到的）
const THUMB_QUEUE_MAX: usize = 400;
/// GIF 動畫最多解出幾個畫格 / 總像素（避免超大動畫吃光記憶體，超過就只取前面一段）
const MAX_ANIM_FRAMES: usize = 300;
const MAX_ANIM_PIXELS: u64 = 64_000_000;
/// 縮圖產生時的最大邊長
const THUMB_GEN_SIDE: u32 = 256;
/// 縮圖快取上限（超過時只保留畫面上看得到的）
const THUMB_CACHE_MAX: usize = 300;
/// 縮圖磁碟快取最多 3 GiB。
const THUMB_DISK_CACHE_LIMIT: u64 = 3 * 1024 * 1024 * 1024;
/// 02：像素改存「未預乘」的 RGBA（01 版存的是預乘值，讀回時會被重複預乘而變暗）
const THUMB_CACHE_MAGIC: &[u8; 8] = b"RYTHMB02";
const THUMB_CACHE_HEADER_BYTES: u64 = 16;
const THUMB_CACHE_MAX_FILE_BYTES: u64 =
    THUMB_CACHE_HEADER_BYTES + (THUMB_GEN_SIDE as u64 * THUMB_GEN_SIDE as u64 * 4);
/// 限制同時解碼數，避免多張高解析度頁面同時解碼造成記憶體尖峰。
const THUMB_WORKERS: usize = 2;
const PAGE_DECODE_WORKERS: usize = 2;
/// 安全上限：避免惡意或損毀的壓縮檔 / 圖片耗盡記憶體或硬碟
const MAX_ENTRY_BYTES: u64 = 256 << 20; // 單一圖片檔（壓縮檔內解壓縮後）最多 256 MiB
const MAX_EXTRACT_TOTAL: u64 = 4 << 30; // 一個 RAR / 7z 的總解壓資料量最多 4 GiB
const MAX_EXTRACT_FILES: usize = 20_000; // 一個壓縮檔最多收幾張圖片
const MAX_SKIPPED_TOTAL: u64 = 16 << 30; // 壓縮檔裡「不顯示的檔案」（影片、PDF 等）宣告大小合計最多 16 GiB
const MAX_ARCHIVE_ENTRIES: usize = 50_000; // 避免異常中央目錄 / 項目數造成大量記憶體與掃描時間
/// 限制 7z 標頭與字典的解碼記憶體；解壓資料仍另由單檔／總量上限限制。
const MAX_7Z_MEMORY_KB: usize = 512 * 1024;
const MAX_DECODE_SIDE: u32 = 20_000; // 解碼時圖片單邊最大像素
const MAX_DECODE_PIXELS: u64 = 80_000_000; // 解碼時圖片總像素上限（約 8000 萬像素）
const MAX_DECODE_ALLOC: u64 = 384 << 20; // 解碼時記憶體配置上限
                                         // SVG 是文字檔，解析後的結構會比原檔大上數倍；原檔（svgz 為解壓縮後）超過這個大小就不解析
const MAX_SVG_TEXT_BYTES: u64 = 64 << 20;

/// 預覽縮圖的大小：預設值與滑桿範圍。Ctrl+滾輪每一格調整 `THUMB_SIZE_STEP`，範圍與滑桿相同。
const THUMB_SIZE_DEFAULT: f32 = 170.0;
const THUMB_SIZE_MIN: f32 = 100.0;
const THUMB_SIZE_MAX: f32 = 240.0;
const THUMB_SIZE_STEP: f32 = 10.0;
/// 側邊欄濾鏡面板的預設高度，以及開啟濾鏡面板時檔案清單至少保留的高度
const FILTER_PANEL_DEFAULT_HEIGHT: f32 = 330.0;
const FILE_LIST_MIN_HEIGHT: f32 = 100.0;
/// 閱讀畫面的縮放比例（%）：Ctrl+滾輪每一格加減 `READER_ZOOM_STEP`
const READER_ZOOM_STEP: u32 = 10;
const READER_ZOOM_MIN: u32 = 10;
const READER_ZOOM_MAX: u32 = 800;
/// 觸控板捲動（以點為單位）累積到這麼多才算滾輪的一格
/// 整個介面的縮放（egui 的 zoom_factor）：每次 10%，範圍 50%–300%
const UI_ZOOM_STEP: f32 = 0.1;
const UI_ZOOM_MIN: f32 = 0.5;
const UI_ZOOM_MAX: f32 = 3.0;
/// 放大鏡：倍率是「相對於目前畫面上的大小」再放大幾倍；大小是正方形的邊長（介面點數）
const MAGNIFIER_ZOOM_DEFAULT: f32 = 2.5;
const MAGNIFIER_ZOOM_MIN: f32 = 1.5;
const MAGNIFIER_ZOOM_MAX: f32 = 8.0;
const MAGNIFIER_SIZE_DEFAULT: f32 = 200.0;
const MAGNIFIER_SIZE_MIN: f32 = 100.0;
const MAGNIFIER_SIZE_MAX: f32 = 600.0;
/// 樹狀資料夾跟隨目前位置：超過這段時間還沒展開到目標（例如磁碟清單還在讀取）就放棄
const TREE_REVEAL_TIMEOUT: Duration = Duration::from_secs(10);
/// 我的最愛最多幾項（state.txt 被竄改成超大檔案時也不會無限增加）
const FAVORITES_LIMIT: usize = 1000;
const FAVORITES_DEFAULT_HEIGHT: f32 = 140.0;
const FAVORITES_MIN_HEIGHT: f32 = 60.0;
/// 我的最愛面板多久重新檢查一次項目是否還存在（每一幀都查磁碟太浪費，網路磁碟也可能很慢）
const FAVORITES_REFRESH: Duration = Duration::from_secs(5);

const WHEEL_POINTS_PER_STEP: f32 = 50.0;

/// 這一幀 Ctrl（macOS 為 Cmd）+ 滾輪要放大（正）或縮小（負）幾格。
/// 滑鼠滾輪一格就是一格；觸控板的細小捲動先累積在 `accum`，滿一格才算。
fn ctrl_wheel_steps(ctx: &egui::Context, accum: &mut f32) -> i32 {
    ctx.input(|i| {
        for event in &i.events {
            if let egui::Event::MouseWheel {
                unit,
                delta,
                modifiers,
            } = event
            {
                if !(modifiers.ctrl || modifiers.command) {
                    continue;
                }
                *accum += match unit {
                    egui::MouseWheelUnit::Point => delta.y,
                    egui::MouseWheelUnit::Line => delta.y * WHEEL_POINTS_PER_STEP,
                    egui::MouseWheelUnit::Page => delta.y * WHEEL_POINTS_PER_STEP * 3.0,
                };
            }
        }
    });
    let steps = (*accum / WHEEL_POINTS_PER_STEP).trunc();
    *accum -= steps * WHEEL_POINTS_PER_STEP;
    steps as i32
}

/// 左側檔案清單的搜尋框的識別碼（用來判斷使用者是否正在打字）
const SEARCH_BOX_ID: &str = "ry_search_box";
/// 「播放設定」視窗裡間隔秒數輸入框的識別碼
const INTERVAL_BOX_ID: &str = "ry_interval_box";

/// 搜尋框 / 間隔輸入框有焦點（正在打字）時，只有這些按鍵還能當快速鍵；
/// 其餘按鍵（字母、數字、空白、Backspace、←/→、Home/End、Esc…）都留給文字輸入，
/// 否則在搜尋框打字會同時觸發翻頁、切換雙頁、關閉檔案等動作。
fn shortcut_allowed_while_typing(k: egui::Key) -> bool {
    matches!(
        k,
        egui::Key::Enter
            | egui::Key::ArrowUp
            | egui::Key::ArrowDown
            | egui::Key::PageUp
            | egui::Key::PageDown
            | egui::Key::F5
            | egui::Key::F11
    )
}

// ───────────────────────── 小工具 ─────────────────────────

/// [video-safety] 診斷用：讀出影片的容器、影格率、時間基準與長度（影片播放時按 I 顯示）
fn probe_video_info(path: &Path) -> Option<String> {
    ffmpeg::init().ok()?;
    let input = ffmpeg::format::input(&path).ok()?;
    let stream = input.streams().best(ffmpeg::media::Type::Video)?;
    let avg = stream.avg_frame_rate();
    let real = stream.rate();
    let tb = stream.time_base();
    let seconds = input.duration() as f64 / 1_000_000.0;
    Some(format!(
        "container={}, avg_fps={}/{}, r_fps={}/{}, time_base={}/{}, duration={:.1}s",
        input.format().name(),
        avg.numerator(),
        avg.denominator(),
        real.numerator(),
        real.denominator(),
        tb.numerator(),
        tb.denominator(),
        seconds
    ))
}

fn path_has_document_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| document::DOCUMENT_EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

fn is_image_name(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| IMAGE_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// 自然排序：page2 < page10（不分大小寫；比較時不配置記憶體，排序大量檔案時比較快）
fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0usize, 0usize);
    while i < ab.len() && j < bb.len() {
        if ab[i].is_ascii_digit() && bb[j].is_ascii_digit() {
            let si = i;
            while i < ab.len() && ab[i].is_ascii_digit() {
                i += 1;
            }
            let sj = j;
            while j < bb.len() && bb[j].is_ascii_digit() {
                j += 1;
            }
            let ta = a[si..i].trim_start_matches('0');
            let tb = b[sj..j].trim_start_matches('0');
            let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
            if ord != Ordering::Equal {
                return ord;
            }
        } else {
            let (Some(ca), Some(cb)) = (a[i..].chars().next(), b[j..].chars().next()) else {
                break;
            };
            let la = ca.to_lowercase().next().unwrap_or(ca);
            let lb = cb.to_lowercase().next().unwrap_or(cb);
            if la != lb {
                return la.cmp(&lb);
            }
            i += ca.len_utf8();
            j += cb.len_utf8();
        }
    }
    (ab.len() - i).cmp(&(bb.len() - j))
}

/// 依介面語言決定「舊式檔名編碼」的偏好順序：0＝Big5 優先，1＝GBK 優先，2＝Shift-JIS 優先。
static NAME_ENCODING_HINT: AtomicU8 = AtomicU8::new(0);

fn set_name_encoding_hint(language: Language) {
    let hint = match language {
        Language::TraditionalChinese | Language::English => 0,
        Language::SimplifiedChinese => 1,
        Language::Japanese => 2,
    };
    NAME_ENCODING_HINT.store(hint, AtomicOrdering::Relaxed);
}

#[derive(Clone, Copy, PartialEq)]
enum LegacyEnc {
    Big5,
    Gbk,
    ShiftJis,
}

impl LegacyEnc {
    fn encoding(self) -> &'static encoding_rs::Encoding {
        match self {
            Self::Big5 => encoding_rs::BIG5,
            Self::Gbk => encoding_rs::GBK,
            Self::ShiftJis => encoding_rs::SHIFT_JIS,
        }
    }
}

/// 繁體／簡體常用字（用來判斷一段文字比較像哪一種中文；挑的是漫畫檔名常見的字）
const COMMON_HANZI_TRAD: &str = "的一是不了人我在有他這中大來上國個到說們為子和你地出道也時年得就那要下以生會自著去之過家學對可她裡後小麼心多天而能好都然沒日於起還發成事只作當想看文無開手十用主行方又如前所本見經頭面公同三已老從動兩長知民樣現分將外但身些與高意進把法此實回二理美點月明其種聲全工己話兒者向情部正名際間因新卷集章篇漫畫記傳物語戰魔王勇異界轉園戀愛少女夢世紀神劍龍妖怪鬼姬獸機械銀河宇宙空歷史英雄常青春校料旅冒險爭平市幻惡使魂靈海風火雷光暗影星雲雨雪花草樹森林山川島城堡塔門窗鏡夜晝朝夕夏秋冬東西南北左右內始終最初編續完結特別番第數據圖片檔案資夾壓縮頁封目錄";
const COMMON_HANZI_SIMP: &str = "的一是不了人我在有他这中大来上国个到说们为子和你地出道也时年得就那要下以生会自著去之过家学对可她里后小么心多天而能好都然没日于起还发成事只作当想看文无开手十用主行方又如前所本见经头面公同三已老从动两长知民样现分将外但身些与高意进把法此实回二理美点月明其种声全工己话儿者向情部正名际间因新卷集章篇漫画记传物语战魔王勇异界转园恋爱少女梦世纪神剑龙妖怪鬼姬兽机械银河宇宙空历史英雄常青春校料旅冒险争平市幻恶使魂灵海风火雷光暗影星云雨雪花草树森林山川岛城堡塔门窗镜夜昼朝夕夏秋冬东西南北左右内始终最初编续完结特别番第数据图片档案资夹压缩页封目录";

/// 用某種編碼解出來的文字「看起來有多合理」：分數越高越像正確的編碼。
fn legacy_name_score(enc: LegacyEnc, text: &str) -> i32 {
    let mut score = 0;
    for ch in text.chars() {
        let code = ch as u32;
        if (0x3040..=0x30FF).contains(&code) {
            // 假名：解成 Shift-JIS 時是強烈的正面訊號；用中文編碼解出假名則多半是解錯了
            score += if enc == LegacyEnc::ShiftJis { 3 } else { -3 };
        } else if (0xFF61..=0xFF9F).contains(&code) {
            // 半形片假名：中文字被錯當成 Shift-JIS 時最常見的亂碼
            score -= 6;
        } else if (0x0370..=0x04FF).contains(&code)
            || (0x2500..=0x257F).contains(&code)
            || (0x2460..=0x24FF).contains(&code)
            || (0x0100..=0x02FF).contains(&code)
            || (0x2190..=0x21FF).contains(&code)
        {
            // 希臘、西里爾、製表線、帶圈數字、帶音標的拉丁字母、箭頭：檔名裡很少見
            score -= 3;
        } else {
            let common = match enc {
                LegacyEnc::Big5 => COMMON_HANZI_TRAD.contains(ch),
                LegacyEnc::Gbk => COMMON_HANZI_SIMP.contains(ch),
                LegacyEnc::ShiftJis => {
                    COMMON_HANZI_TRAD.contains(ch) || COMMON_HANZI_SIMP.contains(ch)
                }
            };
            if common {
                score += 2;
            }
        }
    }
    score
}

/// 判斷一組「不是 UTF-8」的舊式檔名最可能是用哪種編碼存的。
/// 同一個壓縮檔裡的檔名通常是同一種編碼，所以整組一起判斷，比單一檔名準確。
fn detect_legacy_name_encoding(raws: &[&[u8]]) -> LegacyEnc {
    let order = match NAME_ENCODING_HINT.load(AtomicOrdering::Relaxed) {
        1 => [LegacyEnc::Gbk, LegacyEnc::Big5, LegacyEnc::ShiftJis],
        2 => [LegacyEnc::ShiftJis, LegacyEnc::Big5, LegacyEnc::Gbk],
        _ => [LegacyEnc::Big5, LegacyEnc::Gbk, LegacyEnc::ShiftJis],
    };
    let mut best: Option<(i32, LegacyEnc)> = None;
    for enc in order {
        let mut total = 0;
        let mut valid = true;
        for raw in raws {
            match enc
                .encoding()
                .decode_without_bom_handling_and_without_replacement(raw)
            {
                Some(text) => total += legacy_name_score(enc, &text),
                None => {
                    valid = false;
                    break;
                }
            }
        }
        // 分數相同時保留排在前面的（也就是符合介面語言偏好的）
        if valid && best.is_none_or(|(score, _)| total > score) {
            best = Some((total, enc));
        }
    }
    best.map(|(_, enc)| enc).unwrap_or(order[0])
}

/// ZIP 內的檔名：是 UTF-8 就直接用，否則依偵測到的舊式編碼（Big5／GBK／Shift-JIS）解碼。
fn decode_name_with(raw: &[u8], legacy: LegacyEnc) -> String {
    match std::str::from_utf8(raw) {
        Ok(s) => s.to_string(),
        Err(_) => {
            let (text, _, _) = legacy.encoding().decode(raw);
            text.into_owned()
        }
    }
}

/// 讀取檔案，但不超過指定上限。
fn read_file_limited_to(path: &Path, max_bytes: u64) -> Result<Vec<u8>, String> {
    let f = File::open(path).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    f.take(max_bytes + 1)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    if buf.len() as u64 > max_bytes {
        return Err("檔案太大，已略過".to_string());
    }
    Ok(buf)
}

/// 圖片及一般項目的讀取上限。
/// PSD / PSB 只讀合成圖、.clip 只讀 SQLite 區塊：這兩種原始檔常有數百 MB 的圖層資料，
/// 整個讀進來既慢又會超過上限。上限仍然套用在實際讀進來的那一段。
fn read_file_limited(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Seek;
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let mut magic = [0u8; 8];
    let got = f.read_exact(&mut magic).is_ok();
    if got && magic.starts_with(b"8BPS") {
        f.rewind().map_err(|e| e.to_string())?;
        return formats::read_psd_compact(&mut std::io::BufReader::new(f), MAX_ENTRY_BYTES);
    }
    if got && &magic == b"CSFCHUNK" {
        f.rewind().map_err(|e| e.to_string())?;
        return formats::read_clip_compact(&mut std::io::BufReader::new(f), MAX_ENTRY_BYTES);
    }
    drop(f);
    read_file_limited_to(path, MAX_ENTRY_BYTES)
}

const MAX_PDF_BYTES: u64 = 512 << 20; // 單一 PDF 最多 512 MiB

/// 自動判斷格式（JPG / PNG / GIF / BMP / WebP）並解碼，同時限制圖片尺寸與記憶體用量
fn decode_dynamic(bytes: &[u8]) -> Result<image::DynamicImage, String> {
    // image 套件不支援的格式先分流；它們各自在配置記憶體前檢查尺寸上限
    if let Some(format) = formats::sniff(bytes) {
        match format {
            formats::ImgFormat::Psd => {
                return formats::decode_psd(
                    bytes,
                    MAX_DECODE_SIDE,
                    MAX_DECODE_PIXELS,
                    MAX_DECODE_ALLOC,
                )
                .map(image::DynamicImage::ImageRgba8);
            }
            formats::ImgFormat::Jxl => {
                return formats::decode_jxl(
                    bytes,
                    MAX_DECODE_SIDE,
                    MAX_DECODE_PIXELS,
                    MAX_DECODE_ALLOC as usize,
                )
                .map(image::DynamicImage::ImageRgba8);
            }
            formats::ImgFormat::Avif => {
                return decode_avif(bytes).map(image::DynamicImage::ImageRgba8);
            }
            formats::ImgFormat::Svg => {
                return formats::decode_svg(
                    bytes,
                    MAX_SVG_TEXT_BYTES,
                    MAX_DECODE_SIDE,
                    MAX_DECODE_PIXELS,
                    MAX_DECODE_ALLOC,
                )
                .map(image::DynamicImage::ImageRgba8);
            }
            formats::ImgFormat::Clip => {
                let preview = formats::clip_preview(bytes, MAX_ENTRY_BYTES)?;
                // 預覽圖應該是 PNG / JPEG；不接受再包一層需要特別處理的格式，避免遞迴
                if !matches!(
                    formats::sniff(&preview),
                    Some(
                        formats::ImgFormat::Png
                            | formats::ImgFormat::Jpeg
                            | formats::ImgFormat::Webp
                    )
                ) {
                    return Err("CLIP 檔案沒有可顯示的預覽圖".to_string());
                }
                return decode_dynamic(&preview);
            }
            _ => {}
        }
    }
    // 先只讀圖片檔頭取得尺寸，太大的圖片不進入解碼
    let (w, h) = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .into_dimensions()
        .map_err(|e| e.to_string())?;
    if (w as u64) * (h as u64) > MAX_DECODE_PIXELS {
        return Err(format!("圖片尺寸過大（{w}×{h}），已略過"));
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DECODE_SIDE);
    limits.max_image_height = Some(MAX_DECODE_SIDE);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits);
    reader.decode().map_err(|e| e.to_string())
}

#[cfg(test)]
fn safe_decode_page(bytes: &[u8]) -> Result<Vec<(egui::ColorImage, Duration)>, String> {
    safe_decode_page_filtered(bytes, None).map(|(frames, _)| frames)
}

/// 「圖片資訊」視窗用的資料：在背景解碼時順便記下，畫面執行緒不必再讀檔
#[derive(Clone, Copy)]
struct PageMeta {
    /// 依檔頭判斷的格式名稱
    format: &'static str,
    /// 解碼後、套用濾鏡與安全上限縮小之前的尺寸
    width: u32,
    height: u32,
    /// 檔案（或壓縮檔內項目）的大小；PDF 頁面沒有
    file_bytes: Option<u64>,
}

/// 解碼一頁；萬一解碼器遇到損毀的檔案而 panic，只當成這一頁讀取失敗，不讓整個程式當掉。
/// 靜態圖片另外套用縮放濾鏡（`None` 或未啟用就不套用）。
fn safe_decode_page_filtered(
    bytes: &[u8],
    filter: Option<FilterSettings>,
) -> Result<DecodedFrames, String> {
    std::panic::catch_unwind(|| decode_page_filtered(bytes, filter))
        .unwrap_or_else(|_| Err("圖片檔案損毀，解碼時發生錯誤".to_string()))
}

/// 解碼後的圖片要縮到多大。
/// 一般圖片照舊縮到單張貼圖（長邊 ≤ MAX_TEXTURE_SIDE）。
/// 長條圖（長寬比 ≥ 2，例如條漫）若也這樣縮，800×20000 會變成約 164×4096 而看不清楚，
/// 所以改成只限制短邊與總像素，保留原解析度，上傳 GPU 時再切成多張貼圖（見 `tile_image`）。
fn decoded_target_size(w: u32, h: u32) -> (u32, u32) {
    let side = MAX_TEXTURE_SIDE;
    if w <= side && h <= side {
        return (w, h);
    }
    let (long, short) = (w.max(h) as f64, w.min(h).max(1) as f64);
    let factor = if long / short >= 2.0 {
        let pixels = w as f64 * h as f64;
        (side as f64 / short)
            .min((MAX_TILED_PIXELS as f64 / pixels).sqrt())
            .min(1.0)
    } else {
        side as f64 / long
    };
    let scaled = |n: u32| ((n as f64 * factor).floor() as u32).clamp(1, n);
    (scaled(w), scaled(h))
}

/// 解出的畫格，以及原圖尺寸（給「圖片資訊」用）
type DecodedFrames = (Vec<(egui::ColorImage, Duration)>, (u32, u32));

fn decode_image(
    bytes: &[u8],
    filter: Option<FilterSettings>,
) -> Result<(egui::ColorImage, (u32, u32)), String> {
    let img = decode_dynamic(bytes)?;
    let original = (img.width(), img.height());
    let mut rgba = match filter.filter(|f| f.enabled) {
        Some(filter) => {
            // 濾鏡指定的尺寸仍要經過貼圖與記憶體的安全上限，所以放大也不會超出原本的限制
            let (fw, fh) = filter.target_size(img.width(), img.height());
            let (tw, th) = decoded_target_size(fw, fh);
            image_filter::resize(img.into_rgba8(), tw, th, filter.algo)
        }
        None => {
            let (tw, th) = decoded_target_size(img.width(), img.height());
            let img = if (tw, th) != (img.width(), img.height()) {
                img.resize_exact(tw, th, image::imageops::FilterType::Triangle)
            } else {
                img
            };
            img.into_rgba8()
        }
    };
    if let Some(filter) = filter {
        image_filter::apply_tone(&mut rgba, &filter);
    }
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok((
        egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()),
        original,
    ))
}

/// 解出一頁的所有畫格：一般圖片只有一格；多畫格的 GIF 會回傳整段動畫
#[cfg(test)]
fn decode_page(bytes: &[u8]) -> Result<Vec<(egui::ColorImage, Duration)>, String> {
    decode_page_filtered(bytes, None).map(|(frames, _)| frames)
}

/// 濾鏡只套用在靜態圖片；多畫格的動畫照原樣回傳
fn decode_page_filtered(
    bytes: &[u8],
    filter: Option<FilterSettings>,
) -> Result<DecodedFrames, String> {
    let animated = |frames: Vec<(egui::ColorImage, Duration)>| {
        let size = frames
            .first()
            .map_or((0, 0), |(f, _)| (f.size[0] as u32, f.size[1] as u32));
        (frames, size)
    };
    if bytes.starts_with(b"GIF8") {
        if let Some(frames) = decode_gif_frames(bytes) {
            return Ok(animated(frames));
        }
    }
    if bytes.get(8..12) == Some(b"WEBP") {
        if let Some(frames) = decode_webp_frames(bytes) {
            return Ok(animated(frames));
        }
    }
    let (image, original) = decode_image(bytes, filter)?;
    Ok((vec![(image, Duration::ZERO)], original))
}

/// 多畫格 GIF → 每個畫格的圖片與停留時間；單畫格或解不開時回傳 None（改走一般路徑）
fn decode_gif_frames(bytes: &[u8]) -> Option<Vec<(egui::ColorImage, Duration)>> {
    use image::{AnimationDecoder, ImageDecoder};
    // 解碼器會依 GIF 檔頭宣告的畫布大小配置記憶體，所以先檢查，太大就不走動畫路徑
    if bytes.len() < 10 {
        return None;
    }
    let gw = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
    let gh = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
    if gw == 0 || gh == 0 || gw > MAX_TEXTURE_SIDE || gh > MAX_TEXTURE_SIDE {
        return None;
    }
    let mut decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_TEXTURE_SIDE);
    limits.max_image_height = Some(MAX_TEXTURE_SIDE);
    limits.max_alloc = Some(MAX_ANIM_PIXELS.saturating_mul(4));
    decoder.set_limits(limits).ok()?;
    let canvas_pixels = u64::from(gw) * u64::from(gh);
    let max_frames = (MAX_ANIM_PIXELS / canvas_pixels).min(MAX_ANIM_FRAMES as u64) as usize;
    let mut out: Vec<(egui::ColorImage, Duration)> = Vec::new();
    let mut pixels: u64 = 0;
    for frame in decoder.into_frames().take(max_frames) {
        let Ok(frame) = frame else { break };
        let (num, den) = frame.delay().numer_denom_ms();
        let mut ms = if den == 0 {
            100.0
        } else {
            num as f64 / den as f64
        };
        if ms <= 10.0 {
            ms = 100.0; // 和瀏覽器一樣，把過短的停留時間當成 100ms
        }
        let buf = frame.into_buffer();
        let (w, h) = buf.dimensions();
        if w > MAX_TEXTURE_SIDE || h > MAX_TEXTURE_SIDE {
            return None;
        }
        let frame_pixels = w as u64 * h as u64;
        if pixels.saturating_add(frame_pixels) > MAX_ANIM_PIXELS {
            break;
        }
        pixels += frame_pixels;
        out.push((
            egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], buf.as_raw()),
            Duration::from_secs_f64(ms / 1000.0),
        ));
        if out.len() >= MAX_ANIM_FRAMES || pixels >= MAX_ANIM_PIXELS {
            break;
        }
    }
    if out.len() > 1 {
        Some(out)
    } else {
        None
    }
}

/// 多畫格 WebP → 每個畫格的圖片與停留時間；單畫格或無法安全解碼時改走靜態圖片路徑。
fn decode_webp_frames(bytes: &[u8]) -> Option<Vec<(egui::ColorImage, Duration)>> {
    use image::{AnimationDecoder, ImageDecoder};

    let decoder = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    if !decoder.has_animation() {
        return None;
    }
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || w > MAX_TEXTURE_SIDE || h > MAX_TEXTURE_SIDE {
        return None;
    }
    let canvas_pixels = u64::from(w) * u64::from(h);
    let max_frames = (MAX_ANIM_PIXELS / canvas_pixels).min(MAX_ANIM_FRAMES as u64) as usize;

    let mut out = Vec::new();
    let mut pixels = 0_u64;
    for frame in decoder.into_frames().take(max_frames) {
        let frame = frame.ok()?;
        let (num, den) = frame.delay().numer_denom_ms();
        let mut ms = if den == 0 || num == 0 { 100 } else { num / den };
        if ms <= 10 {
            ms = 100; // 和 GIF、瀏覽器一致：過短的停留時間當成 100ms
        }
        let buffer = frame.into_buffer();
        let (fw, fh) = buffer.dimensions();
        if fw == 0 || fh == 0 || fw > MAX_TEXTURE_SIDE || fh > MAX_TEXTURE_SIDE {
            return None;
        }
        let frame_pixels = fw as u64 * fh as u64;
        if pixels.saturating_add(frame_pixels) > MAX_ANIM_PIXELS {
            break;
        }
        pixels += frame_pixels;
        out.push((
            egui::ColorImage::from_rgba_unmultiplied([fw as usize, fh as usize], buffer.as_raw()),
            Duration::from_millis(ms as u64),
        ));
        if out.len() >= MAX_ANIM_FRAMES || pixels >= MAX_ANIM_PIXELS {
            break;
        }
    }
    (out.len() > 1).then_some(out)
}

/// 解碼後、還沒上傳 GPU 的一個畫格。GPU 貼圖單邊有上限，長條圖會切成多塊；
/// 每塊記住它在整張圖裡的像素範圍，繪製時再拼回去。
struct TiledImage {
    size: [usize; 2],
    tiles: Vec<(egui::ColorImage, egui::Rect)>,
}

fn tile_image(image: egui::ColorImage) -> TiledImage {
    let [w, h] = image.size;
    let side = MAX_TEXTURE_SIDE as usize;
    let pixel_rect = |x: usize, y: usize, tw: usize, th: usize| {
        egui::Rect::from_min_size(
            egui::pos2(x as f32, y as f32),
            egui::vec2(tw as f32, th as f32),
        )
    };
    if w <= side && h <= side {
        return TiledImage {
            size: [w, h],
            tiles: vec![(image, pixel_rect(0, 0, w, h))],
        };
    }
    let mut tiles = Vec::new();
    for y in (0..h).step_by(side) {
        let th = side.min(h - y);
        for x in (0..w).step_by(side) {
            let tw = side.min(w - x);
            let mut pixels = Vec::with_capacity(tw * th);
            for row in y..y + th {
                let start = row * w + x;
                pixels.extend_from_slice(&image.pixels[start..start + tw]);
            }
            tiles.push((
                egui::ColorImage {
                    size: [tw, th],
                    pixels,
                },
                pixel_rect(x, y, tw, th),
            ));
        }
    }
    TiledImage {
        size: [w, h],
        tiles,
    }
}

/// 已上傳 GPU 的一個畫格：一張或多張貼圖，以及整張圖的像素大小
#[derive(Clone)]
struct PageTexture {
    size: egui::Vec2,
    /// 每張貼圖，以及它在整張圖裡的像素範圍
    tiles: Vec<(egui::TextureHandle, egui::Rect)>,
}

impl PageTexture {
    fn bytes(&self) -> usize {
        self.tiles
            .iter()
            .map(|(texture, _)| {
                let size = texture.size();
                size[0] * size[1] * 4
            })
            .sum()
    }
}

/// 把整張頁面中 `region`（像素座標）這一塊畫到螢幕上的 `dest`；跨越多張貼圖時逐張畫。
/// 相鄰貼圖的接縫由同一個整數像素座標換算而來，所以不會出現縫隙。
fn paint_texture_region(
    painter: &egui::Painter,
    texture: &PageTexture,
    region: egui::Rect,
    dest: egui::Rect,
) {
    if region.width() <= 0.0 || region.height() <= 0.0 {
        return;
    }
    let to_dest = |p: egui::Pos2| {
        egui::pos2(
            dest.left() + (p.x - region.left()) / region.width() * dest.width(),
            dest.top() + (p.y - region.top()) / region.height() * dest.height(),
        )
    };
    for (handle, tile) in &texture.tiles {
        if !tile.intersects(region) {
            continue;
        }
        let part = tile.intersect(region);
        if part.width() <= 0.0 || part.height() <= 0.0 {
            continue;
        }
        let uv = egui::Rect::from_min_max(
            egui::pos2(
                (part.left() - tile.left()) / tile.width(),
                (part.top() - tile.top()) / tile.height(),
            ),
            egui::pos2(
                (part.right() - tile.left()) / tile.width(),
                (part.bottom() - tile.top()) / tile.height(),
            ),
        );
        painter.image(
            handle.id(),
            egui::Rect::from_min_max(to_dest(part.min), to_dest(part.max)),
            uv,
            egui::Color32::WHITE,
        );
    }
}

/// 一頁的內容：一般圖片只有 1 個畫格，GIF 動畫有多個
struct PageImage {
    frames: Vec<(PageTexture, Duration)>,
    duration: Duration,
    /// 所有畫格的貼圖約佔多少記憶體（寬 × 高 × 4）
    bytes: usize,
    meta: Option<PageMeta>,
}

impl PageImage {
    /// 播放了 elapsed 這麼久之後該顯示哪一格，以及距離下一格還有多久（靜態圖回傳 None）
    fn frame_at(
        &self,
        elapsed: Duration,
        loop_animation: bool,
    ) -> (&PageTexture, Option<Duration>) {
        if self.frames.len() <= 1 {
            return (&self.frames[0].0, None);
        }
        let total_ms = self.duration.as_millis().max(1);
        let elapsed_ms = elapsed.as_millis();
        if !loop_animation && elapsed_ms >= total_ms {
            return (&self.frames.last().unwrap().0, None);
        }
        let mut pos = if loop_animation {
            elapsed_ms % total_ms
        } else {
            elapsed_ms
        };
        for (tex, d) in &self.frames {
            let dm = d.as_millis();
            if pos < dm {
                return (tex, Some(Duration::from_millis((dm - pos) as u64)));
            }
            pos -= dm;
        }
        (&self.frames[0].0, Some(Duration::from_millis(50)))
    }

    fn animation_duration(&self) -> Option<Duration> {
        (self.frames.len() > 1).then_some(self.duration)
    }
}

/// 頁面的載入狀態：解碼在背景執行緒做，翻頁時不會卡住畫面
enum Slot {
    Pending,
    Ready(PageImage),
    Failed(String),
}

/// 頁面內容的來源。讀檔 / 解壓縮一律交給背景執行緒，主執行緒（畫面）不碰磁碟，翻頁才不會卡
enum PageSource {
    File(PathBuf),
    ZipEntry {
        path: PathBuf,
        index: usize,
    },
    PdfPage {
        pdf: Arc<hayro::hayro_syntax::Pdf>,
        index: usize,
    },
}

struct PageJob {
    gen: u64,
    index: usize,
    source: PageSource,
    /// 要套用的縮放濾鏡（PDF 與未啟用時為 `None`）
    filter: Option<FilterSettings>,
}

struct PageResult {
    gen: u64,
    index: usize,
    frames: Result<(Vec<(TiledImage, Duration)>, PageMeta), String>,
}

/// 從 ZIP 讀出一個檔案，同時限制實際讀取量
fn read_zip_file(archive: &mut zip::ZipArchive<File>, idx: usize) -> Result<Vec<u8>, String> {
    let mut f = archive.by_index(idx).map_err(|e| e.to_string())?;
    let cap = f.size().min(64 << 20) as usize;
    let mut buf = Vec::with_capacity(cap);
    // 檔頭宣告的大小可能是假的，實際讀取時也要設上限（防 zip bomb）
    (&mut f)
        .take(MAX_ENTRY_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    if buf.len() as u64 > MAX_ENTRY_BYTES {
        return Err("這個檔案解壓縮後太大，已略過".to_string());
    }
    Ok(buf)
}

/// 背景執行緒用：每次自己開一個 ZIP 把手（不和畫面共用，也不長期占著檔案，關書後不會鎖住壓縮檔）
struct ZipReaderCache {
    path: PathBuf,
    len: u64,
    modified: Option<SystemTime>,
    archive: zip::ZipArchive<File>,
}

thread_local! {
    /// 每個背景執行緒各自記住最近開過的一個 ZIP。
    /// ZIP 開啟時要解析整個中央目錄，項目上萬個時每讀一頁都重做會很慢。
    static ZIP_READER_CACHE: std::cell::RefCell<Option<ZipReaderCache>> =
        const { std::cell::RefCell::new(None) };
}

/// 讀取 ZIP 內的某一項；同一個 ZIP 連續讀取時沿用已開啟的檔案。
/// 檔案大小或修改時間變了就重新開啟，讀取出錯時也丟掉快取，避免沿用壞掉的狀態。
fn with_cached_zip<T>(
    path: &Path,
    read: impl FnOnce(&mut zip::ZipArchive<File>) -> Result<T, String>,
) -> Result<T, String> {
    let metadata = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let len = metadata.len();
    let modified = metadata.modified().ok();
    ZIP_READER_CACHE.with(|cell| {
        let mut slot = cell.borrow_mut();
        let reusable = matches!(
            &*slot,
            Some(cached) if cached.path == path && cached.len == len && cached.modified == modified
        );
        if !reusable {
            let file = File::open(path).map_err(|e| e.to_string())?;
            let archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
            *slot = Some(ZipReaderCache {
                path: path.to_path_buf(),
                len,
                modified,
                archive,
            });
        }
        let Some(cached) = slot.as_mut() else {
            return Err("內部錯誤：ZIP 快取不存在".to_string());
        };
        let result = read(&mut cached.archive);
        if result.is_err() {
            *slot = None;
        }
        result
    })
}

fn load_page_bytes(source: PageSource) -> Result<Vec<u8>, String> {
    match source {
        PageSource::File(path) => read_file_limited(&path),
        PageSource::ZipEntry { path, index } => {
            with_cached_zip(&path, |archive| read_zip_file(archive, index))
        }
        PageSource::PdfPage { .. } => Err("內部錯誤：PDF 頁面需直接繪製".to_string()),
    }
}

fn render_pdf_page(
    pdf: &hayro::hayro_syntax::Pdf,
    index: usize,
    render_side_limit: u32,
) -> Result<egui::ColorImage, String> {
    let page = pdf
        .pages()
        .get(index)
        .ok_or_else(|| "PDF 頁碼超出範圍".to_string())?;
    let (w, h) = page.render_dimensions();
    let max_side = w.max(h).max(1.0);
    let scale = (render_side_limit as f32 / max_side).min(2.0);
    let settings = hayro::PixmapSettings {
        x_scale: scale,
        y_scale: scale,
        bg_color: hayro::vello_cpu::color::palette::css::WHITE,
    };
    let rendered = hayro::render(
        page,
        &hayro::RenderCache::new(),
        &hayro::hayro_interpret::InterpreterSettings::default(),
        &hayro::RenderSettings::default(),
        &settings,
    );
    let size = [rendered.width() as usize, rendered.height() as usize];
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        size,
        rendered.data_as_u8_slice(),
    ))
}

fn load_page_frames(
    source: PageSource,
    filter: Option<FilterSettings>,
) -> Result<(Vec<(TiledImage, Duration)>, PageMeta), String> {
    // 切塊也在背景執行緒做，畫面執行緒只負責上傳貼圖
    load_page_images(source, filter).map(|(frames, meta)| {
        let frames = frames
            .into_iter()
            .map(|(image, delay)| (tile_image(image), delay))
            .collect();
        (frames, meta)
    })
}

fn load_page_images(
    source: PageSource,
    filter: Option<FilterSettings>,
) -> Result<(Vec<(egui::ColorImage, Duration)>, PageMeta), String> {
    match source {
        PageSource::PdfPage { pdf, index } => {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                render_pdf_page(&pdf, index, MAX_TEXTURE_SIDE)
            }))
            .unwrap_or_else(|_| Err("PDF 頁面損毀，繪製時發生錯誤".to_string()))
            .map(|image| {
                let meta = PageMeta {
                    format: "PDF",
                    width: image.size[0] as u32,
                    height: image.size[1] as u32,
                    file_bytes: None,
                };
                (vec![(image, Duration::ZERO)], meta)
            })
        }
        other => {
            let bytes = load_page_bytes(other)?;
            let (frames, (width, height)) = safe_decode_page_filtered(&bytes, filter)?;
            let meta = PageMeta {
                format: formats::sniff(&bytes).map_or("?", formats::ImgFormat::label),
                width,
                height,
                file_bytes: Some(bytes.len() as u64),
            };
            Ok((frames, meta))
        }
    }
}

fn spawn_page_workers(
    ctx: egui::Context,
    gen: Arc<AtomicU64>,
    view_page: Arc<AtomicUsize>,
) -> (Sender<PageJob>, Receiver<PageResult>) {
    let (job_tx, job_rx) = mpsc::channel::<PageJob>();
    let (res_tx, res_rx) = mpsc::channel::<PageResult>();
    let job_rx = Arc::new(Mutex::new(job_rx));
    for _ in 0..PAGE_DECODE_WORKERS {
        let job_rx = job_rx.clone();
        let res_tx = res_tx.clone();
        let ctx = ctx.clone();
        let gen = gen.clone();
        let view_page = view_page.clone();
        std::thread::spawn(move || loop {
            let job = {
                let guard = match job_rx.lock() {
                    Ok(g) => g,
                    Err(_) => return,
                };
                match guard.recv() {
                    Ok(j) => j,
                    Err(_) => return,
                }
            };
            if job.gen != gen.load(SeqCst) {
                continue; // 已經換書了
            }
            if job.index.abs_diff(view_page.load(SeqCst)) > CACHE_RADIUS + 2 {
                continue; // 使用者已經翻得很遠，這頁不用解了
            }
            // 讀檔 / 開 ZIP / 解碼任何一步 panic，都只讓這一頁失敗；
            // 否則 worker 會直接結束，且只有 PAGE_DECODE_WORKERS 個，死光後所有頁面會永遠停在「載入中」
            let (source, filter) = (job.source, job.filter);
            let frames = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                load_page_frames(source, filter)
            }))
            .unwrap_or_else(|_| Err("讀取頁面時發生內部錯誤（檔案可能已損毀）".to_string()));
            let sent = res_tx.send(PageResult {
                gen: job.gen,
                index: job.index,
                frames,
            });
            if sent.is_err() {
                return;
            }
            ctx.request_repaint();
        });
    }
    (job_tx, res_rx)
}

/// 檔名裡的控制字元，以及會改變文字顯示方向的 Unicode 字元，
/// 可以把「evil\u{202E}gpj.exe」這類檔名偽裝成別的樣子，所以顯示時一律濾掉
fn is_unsafe_display_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}')
        || ('\u{202A}'..='\u{202E}').contains(&c)
        || ('\u{2066}'..='\u{2069}').contains(&c)
}

fn display_name(name: &str) -> String {
    name.chars()
        .filter(|c| !is_unsafe_display_char(*c))
        .collect()
}

fn format_size(b: u64) -> String {
    if b >= 1 << 20 {
        format!("{:.1} MB", b as f64 / 1_048_576.0)
    } else if b >= 1 << 10 {
        format!("{:.0} KB", b as f64 / 1024.0)
    } else {
        format!("{b} B")
    }
}

fn format_cache_size(bytes: u64) -> String {
    if bytes >= 1 << 30 {
        format!("{:.2} GB", bytes as f64 / (1_u64 << 30) as f64)
    } else {
        format_size(bytes)
    }
}

fn format_video_time(milliseconds: i64) -> String {
    let seconds = (milliseconds.max(0) / 1000) as u64;
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        (seconds / 60) % 60,
        seconds % 60
    )
}

fn apply_page_scrollbar_style(ui: &mut egui::Ui) -> Arc<egui::Style> {
    let previous = ui.style().clone();
    let style = ui.style_mut();
    style.spacing.scroll.floating = false;
    style.spacing.scroll.bar_width = 15.0;
    style.spacing.scroll.foreground_color = false;
    style.visuals.extreme_bg_color = egui::Color32::from_gray(70);
    style.visuals.widgets.inactive.bg_fill = egui::Color32::from_gray(125);
    style.visuals.widgets.hovered.bg_fill = egui::Color32::from_gray(145);
    style.visuals.widgets.active.bg_fill = egui::Color32::from_gray(160);
    previous
}

fn restore_ui_style(ui: &mut egui::Ui, previous: Arc<egui::Style>) {
    *ui.style_mut() = (*previous).clone();
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

/// 找「桌面 / 下載 / 圖片…」這類使用者資料夾（也考慮 OneDrive 備份後的位置）
fn known_folder(names: &[&str]) -> Option<PathBuf> {
    let mut bases: Vec<PathBuf> = Vec::new();
    if let Some(h) = home_dir() {
        bases.push(h);
    }
    // 優先使用使用者設定檔底下的標準路徑；OneDrive 只有在標準目錄不存在時才回退。
    if let Some(o) = std::env::var_os("OneDrive") {
        let onedrive = PathBuf::from(o);
        if !bases.contains(&onedrive) {
            bases.push(onedrive);
        }
    }
    for b in &bases {
        for n in names {
            let p = b.join(n);
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    None
}

// ───────────────────────── 檔案清單與排序 ─────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum EntryKind {
    Image,
    Video,
    Archive,
    Pdf,
    /// 文字文件（TXT、Markdown、Word、ODT）
    Document,
    Folder,
}

#[derive(Clone)]
struct FileEntry {
    path: PathBuf,
    name: String,
    /// 小寫檔名（搜尋比對用，掃描時算一次就好）
    name_lower: String,
    ext: String,
    modified: SystemTime,
    size: u64,
    kind: EntryKind,
}

#[derive(Clone, Copy, PartialEq)]
enum SortKey {
    Name,
    Type,
    Modified,
    Size,
}

#[derive(Clone, Copy, PartialEq)]
struct SortSpec {
    key: SortKey,
    asc: bool,
}

/// 掃描資料夾：收支援的圖片、壓縮檔，以及子資料夾
/// 這個目錄項目是不是資料夾（符號連結與 junction 會跟隨到目標再判斷）
fn entry_is_dir(e: &std::fs::DirEntry) -> bool {
    match e.file_type() {
        Ok(kind) if kind.is_dir() => true,
        Ok(kind) if kind.is_symlink() => e.path().is_dir(),
        _ => false,
    }
}

fn scan_dir(dir: &Path) -> Vec<FileEntry> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let Ok(mut meta) = e.metadata() else { continue };
        // 符號連結與 junction：`DirEntry::metadata` 不會跟隨連結，要另外查連結指向的目標
        if meta.file_type().is_symlink() {
            match std::fs::metadata(e.path()) {
                Ok(target) => meta = target,
                Err(_) => continue, // 失效的連結
            }
        }
        let is_dir = meta.is_dir();
        if is_dir && is_hidden(&e) {
            continue;
        }
        if !is_dir && !meta.is_file() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        let ext = if is_dir {
            String::new()
        } else {
            Path::new(&name)
                .extension()
                .and_then(|x| x.to_str())
                .unwrap_or("")
                .to_ascii_lowercase()
        };
        let kind = if is_dir {
            EntryKind::Folder
        } else if IMAGE_EXTS.contains(&ext.as_str()) {
            EntryKind::Image
        } else if VIDEO_EXTS.contains(&ext.as_str()) {
            EntryKind::Video
        } else if ARCHIVE_EXTS.contains(&ext.as_str()) {
            EntryKind::Archive
        } else if ext == "pdf" {
            EntryKind::Pdf
        } else if document::DOCUMENT_EXTS.contains(&ext.as_str()) {
            EntryKind::Document
        } else {
            continue;
        };
        out.push(FileEntry {
            path: e.path(),
            name_lower: name.to_lowercase(),
            name,
            ext,
            modified: meta.modified().unwrap_or(UNIX_EPOCH),
            size: meta.len(),
            kind,
        });
    }
    out
}

fn sort_entries(v: &mut [FileEntry], spec: SortSpec) {
    v.sort_by(|a, b| {
        // 資料夾永遠排在檔案前面（遞增 / 遞減只影響各自群組內的順序）
        let fa = a.kind == EntryKind::Folder;
        let fb = b.kind == EntryKind::Folder;
        if fa != fb {
            return if fa {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        // 資料夾本身的 metadata 長度不是資料夾內容大小，大小排序時資料夾仍依名稱排列。
        if fa && spec.key == SortKey::Size {
            return natural_cmp(&a.name, &b.name);
        }
        let ord = match spec.key {
            SortKey::Name => natural_cmp(&a.name, &b.name),
            SortKey::Type => a
                .ext
                .cmp(&b.ext)
                .then_with(|| natural_cmp(&a.name, &b.name)),
            SortKey::Modified => a
                .modified
                .cmp(&b.modified)
                .then_with(|| natural_cmp(&a.name, &b.name)),
            SortKey::Size => a
                .size
                .cmp(&b.size)
                .then_with(|| natural_cmp(&a.name, &b.name)),
        };
        if spec.asc {
            ord
        } else {
            ord.reverse()
        }
    });
}

fn format_entry_info(e: &FileEntry) -> String {
    let dt: chrono::DateTime<chrono::Local> = e.modified.into();
    let name = display_name(&e.name);
    if e.kind == EntryKind::Folder {
        format!("{}\n{}", name, dt.format("%Y-%m-%d %H:%M"))
    } else {
        format!(
            "{}\n{}　{}",
            name,
            dt.format("%Y-%m-%d %H:%M"),
            format_size(e.size)
        )
    }
}

fn list_images(dir: &Path, spec: SortSpec) -> Result<Vec<PathBuf>, String> {
    let mut entries: Vec<FileEntry> = scan_dir(dir)
        .into_iter()
        .filter(|e| e.kind == EntryKind::Image)
        .collect();
    if entries.is_empty() {
        return Err("這個資料夾裡沒有支援的圖片".to_string());
    }
    sort_entries(&mut entries, spec);
    Ok(entries.into_iter().map(|e| e.path).collect())
}

// ───────────────────────── 書（資料夾 / ZIP / RAR / 7z） ─────────────────────────

enum Book {
    Folder {
        files: Vec<PathBuf>,
    },
    Zip {
        archive: zip::ZipArchive<File>,
        entries: Vec<(usize, String)>,
        skipped_entries: usize,
    },
    /// RAR / 7z：先把圖片解壓縮到暫存資料夾，關閉時自動刪除
    Extracted {
        files: Vec<PathBuf>,
        names: Vec<String>,
        /// 暫存資料夾（隨機名稱）；這個值被丟棄時會自動刪除整個資料夾
        _dir: tempfile::TempDir,
    },
    Pdf {
        pdf: Arc<hayro::hayro_syntax::Pdf>,
        page_count: usize,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum ArcKind {
    Zip,
    Rar,
    SevenZ,
}

/// 先看檔案開頭的特徵碼（所以副檔名錯了也能開，例如實際是 ZIP 的 .cbr），
/// 認不出來才看副檔名
fn detect_archive(path: &Path) -> Option<ArcKind> {
    if path.is_dir() {
        return None;
    }
    if let Ok(mut f) = File::open(path) {
        let mut head = [0u8; 8];
        let n = f.read(&mut head).unwrap_or(0);
        let h = &head[..n];
        if h.starts_with(b"PK\x03\x04") || h.starts_with(b"PK\x05\x06") {
            return Some(ArcKind::Zip);
        }
        if h.starts_with(b"Rar!\x1a\x07") {
            return Some(ArcKind::Rar);
        }
        if h.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) {
            return Some(ArcKind::SevenZ);
        }
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "zip" | "cbz" => Some(ArcKind::Zip),
        "rar" | "cbr" => Some(ArcKind::Rar),
        "7z" | "cb7" => Some(ArcKind::SevenZ),
        _ => None,
    }
}

enum LoadMsg {
    /// 文字文件載入完成，以及使用者指定的編碼
    Document(
        Result<Box<document::Document>, String>,
        Option<&'static str>,
    ),
    Progress(usize),
    Done(Result<(Book, PathBuf), String>),
}

const PDF_CACHE_CAPACITY: usize = 3;
/// 快取中 PDF 檔案大小合計上限（每份 PDF 整個讀進記憶體，3 份 512 MiB 的 PDF 會吃掉 1.5 GB）
const PDF_CACHE_MAX_BYTES: u64 = 768 << 20;

macro_rules! pdf_debug {
    ($($arg:tt)*) => {{
        #[cfg(debug_assertions)]
        eprintln!("[DEBUG] {}", format_args!($($arg)*));
    }};
}

#[cfg(debug_assertions)]
fn pdf_file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "<unknown>".to_string())
}

#[derive(Clone, PartialEq, Eq)]
struct PdfCacheKey {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
}

struct CachedPdf {
    key: PdfCacheKey,
    pdf: Arc<hayro::hayro_syntax::Pdf>,
    page_count: usize,
}

struct PdfParseCache {
    // Oldest entry is at the front; the most recently used is at the back.
    entries: Mutex<VecDeque<CachedPdf>>,
}

impl PdfParseCache {
    fn new() -> Self {
        Self {
            entries: Mutex::new(VecDeque::new()),
        }
    }

    fn get(&self, key: &PdfCacheKey) -> Option<(Arc<hayro::hayro_syntax::Pdf>, usize)> {
        let mut entries = self.entries.lock().ok()?;
        if let Some(index) = entries.iter().position(|entry| entry.key == *key) {
            let entry = entries.remove(index)?;
            let result = (entry.pdf.clone(), entry.page_count);
            entries.push_back(entry);
            return Some(result);
        }

        // A changed file at the same normalized path invalidates its old entry.
        #[cfg(debug_assertions)]
        let invalidated: Vec<_> = entries
            .iter()
            .filter(|entry| entry.key.path == key.path)
            .map(|entry| {
                (
                    pdf_file_name(&entry.key.path),
                    entry.key.size != key.size,
                    entry.key.modified != key.modified,
                )
            })
            .collect();
        entries.retain(|entry| entry.key.path != key.path);
        drop(entries);
        #[cfg(debug_assertions)]
        for (file, size_changed, modified_changed) in invalidated {
            pdf_debug!(
                "PDF_CACHE_INVALIDATED file={} size_changed={} modified_changed={}",
                file,
                size_changed,
                modified_changed
            );
        }
        None
    }

    fn insert(
        &self,
        key: PdfCacheKey,
        pdf: Arc<hayro::hayro_syntax::Pdf>,
        page_count: usize,
    ) -> Option<(usize, Option<PathBuf>)> {
        let mut entries = self.entries.lock().ok()?;
        entries.retain(|entry| entry.key.path != key.path);
        #[cfg(debug_assertions)]
        let file = pdf_file_name(&key.path);
        entries.push_back(CachedPdf {
            key,
            pdf,
            page_count,
        });
        // 數量或總大小超過上限就淘汰最舊的，但至少保留剛放進去的這一份
        let mut evicted = None;
        while entries.len() > 1
            && (entries.len() > PDF_CACHE_CAPACITY
                || entries
                    .iter()
                    .fold(0_u64, |sum, entry| sum.saturating_add(entry.key.size))
                    > PDF_CACHE_MAX_BYTES)
        {
            evicted = entries.pop_front().map(|entry| entry.key.path);
        }
        let count = entries.len();
        pdf_debug!("PDF_CACHE_INSERT file={} entries={}", file, count);
        #[cfg(debug_assertions)]
        if let Some(path) = evicted.as_ref() {
            pdf_debug!(
                "PDF_CACHE_EVICT file={} entries={}",
                pdf_file_name(path),
                count
            );
        }
        Some((count, evicted))
    }
}

fn pdf_cache_key(path: &Path) -> std::io::Result<PdfCacheKey> {
    let path = std::fs::canonicalize(path)?;
    let metadata = std::fs::metadata(&path)?;
    if !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "PDF path is not a file",
        ));
    }
    Ok(PdfCacheKey {
        path,
        size: metadata.len(),
        modified: metadata.modified()?,
    })
}

struct PdfLoadRequest {
    path: PathBuf,
    key: PdfCacheKey,
    cancel: Arc<AtomicBool>,
    tx: Sender<LoadMsg>,
}

struct PdfLoadOutcome {
    result: Result<(Book, PathBuf), String>,
    #[cfg(debug_assertions)]
    parse_completed: bool,
    #[cfg(debug_assertions)]
    parse_succeeded: bool,
    #[cfg(debug_assertions)]
    cache_inserted: bool,
}

struct PdfWorkerState {
    pending: Option<PdfLoadRequest>,
    shutdown: bool,
}

struct PdfWorkerQueue {
    state: Mutex<PdfWorkerState>,
    ready: Condvar,
}

struct PdfLoader {
    queue: Arc<PdfWorkerQueue>,
}

impl PdfLoader {
    fn new(cache: Arc<PdfParseCache>) -> Self {
        let queue = Arc::new(PdfWorkerQueue {
            state: Mutex::new(PdfWorkerState {
                pending: None,
                shutdown: false,
            }),
            ready: Condvar::new(),
        });
        let worker_queue = queue.clone();
        std::thread::spawn(move || loop {
            let request = {
                let Ok(mut state) = worker_queue.state.lock() else {
                    return;
                };
                let mut state = loop {
                    if state.shutdown {
                        return;
                    }
                    if state.pending.is_some() {
                        break state;
                    }
                    state = match worker_queue.ready.wait(state) {
                        Ok(state) => state,
                        Err(_) => return,
                    };
                };
                state.pending.take()
            };

            let Some(request) = request else {
                continue;
            };
            if request.cancel.load(SeqCst) {
                continue;
            }

            let outcome = load_pdf_for_cache(&request, &cache);
            // Cache insertion happens even when the UI has cancelled this request.
            // Its receiver belongs only to that request, so it cannot install into
            // a later book after the Loading value has been replaced or dropped.
            let cancelled = request.cancel.load(SeqCst);
            #[cfg(debug_assertions)]
            if cancelled && outcome.parse_completed {
                pdf_debug!(
                    "PDF_PARSE_COMPLETED_AFTER_CANCEL file={} parse_success={} cache_inserted={}",
                    pdf_file_name(&request.path),
                    outcome.parse_succeeded,
                    outcome.cache_inserted
                );
            }
            if !cancelled {
                let _ = request.tx.send(LoadMsg::Done(outcome.result));
            }
        });
        Self { queue }
    }

    fn submit(&self, request: PdfLoadRequest) -> bool {
        let Ok(mut state) = self.queue.state.lock() else {
            return false;
        };
        if state.shutdown {
            return false;
        }
        if let Some(replaced) = state.pending.replace(request) {
            replaced.cancel.store(true, SeqCst);
        }
        self.queue.ready.notify_one();
        true
    }
}

impl Drop for PdfLoader {
    fn drop(&mut self) {
        if let Ok(mut state) = self.queue.state.lock() {
            state.shutdown = true;
            if let Some(pending) = state.pending.take() {
                pending.cancel.store(true, SeqCst);
            }
            self.queue.ready.notify_all();
        }
    }
}

fn load_pdf_for_cache(request: &PdfLoadRequest, cache: &PdfParseCache) -> PdfLoadOutcome {
    #[cfg(debug_assertions)]
    let file = pdf_file_name(&request.path);
    let current_key = match pdf_cache_key(&request.path) {
        Ok(key) => key,
        Err(error) => {
            return PdfLoadOutcome {
                result: Err(format!("無法檢查 PDF 檔案：{error}")),
                #[cfg(debug_assertions)]
                parse_completed: false,
                #[cfg(debug_assertions)]
                parse_succeeded: false,
                #[cfg(debug_assertions)]
                cache_inserted: false,
            }
        }
    };
    if current_key != request.key {
        return PdfLoadOutcome {
            result: Err("PDF 檔案在載入前已變更，請重新開啟".to_string()),
            #[cfg(debug_assertions)]
            parse_completed: false,
            #[cfg(debug_assertions)]
            parse_succeeded: false,
            #[cfg(debug_assertions)]
            cache_inserted: false,
        };
    }
    #[cfg(debug_assertions)]
    let lookup_started = Instant::now();
    if let Some((pdf, page_count)) = cache.get(&request.key) {
        pdf_debug!(
            "PDF_CACHE_HIT file={} lookup_elapsed_ms={} skipped_Book::open=true",
            file,
            lookup_started.elapsed().as_millis()
        );
        return PdfLoadOutcome {
            result: Ok((Book::Pdf { pdf, page_count }, request.path.clone())),
            #[cfg(debug_assertions)]
            parse_completed: false,
            #[cfg(debug_assertions)]
            parse_succeeded: false,
            #[cfg(debug_assertions)]
            cache_inserted: false,
        };
    }

    #[cfg(debug_assertions)]
    let parse_started = Instant::now();
    pdf_debug!("PDF_PARSE_START file={}", file);
    let parsed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Book::open(
            &request.path,
            SortSpec {
                key: SortKey::Name,
                asc: true,
            },
        )
    }));
    #[cfg(debug_assertions)]
    let parse_succeeded = matches!(&parsed, Ok(Ok(_)));
    pdf_debug!(
        "PDF_PARSE_DONE file={} elapsed_ms={} success={}",
        file,
        parse_started.elapsed().as_millis(),
        parse_succeeded
    );
    let parsed = match parsed {
        Ok(Ok(parsed)) => parsed,
        Ok(Err(error)) => {
            return PdfLoadOutcome {
                result: Err(error),
                #[cfg(debug_assertions)]
                parse_completed: true,
                #[cfg(debug_assertions)]
                parse_succeeded: false,
                #[cfg(debug_assertions)]
                cache_inserted: false,
            }
        }
        Err(_) => {
            return PdfLoadOutcome {
                result: Err("PDF 檔案損毀，讀取時發生錯誤".to_string()),
                #[cfg(debug_assertions)]
                parse_completed: true,
                #[cfg(debug_assertions)]
                parse_succeeded: false,
                #[cfg(debug_assertions)]
                cache_inserted: false,
            }
        }
    };
    let (book, _, _) = parsed;
    let (pdf, page_count) = match book {
        Book::Pdf { pdf, page_count } => (pdf, page_count),
        _ => {
            return PdfLoadOutcome {
                result: Err("PDF 載入回傳了非 PDF 書本".to_string()),
                #[cfg(debug_assertions)]
                parse_completed: true,
                #[cfg(debug_assertions)]
                parse_succeeded: false,
                #[cfg(debug_assertions)]
                cache_inserted: false,
            }
        }
    };

    let current_key = match pdf_cache_key(&request.path) {
        Ok(key) => key,
        Err(error) => {
            return PdfLoadOutcome {
                result: Err(format!("無法重新檢查 PDF 檔案：{error}")),
                #[cfg(debug_assertions)]
                parse_completed: true,
                #[cfg(debug_assertions)]
                parse_succeeded: true,
                #[cfg(debug_assertions)]
                cache_inserted: false,
            }
        }
    };
    if current_key != request.key {
        return PdfLoadOutcome {
            result: Err("PDF 檔案在解析期間已變更，結果未快取".to_string()),
            #[cfg(debug_assertions)]
            parse_completed: true,
            #[cfg(debug_assertions)]
            parse_succeeded: true,
            #[cfg(debug_assertions)]
            cache_inserted: false,
        };
    }

    #[cfg(debug_assertions)]
    let cache_inserted = cache
        .insert(request.key.clone(), pdf.clone(), page_count)
        .is_some();
    #[cfg(not(debug_assertions))]
    drop(cache.insert(request.key.clone(), pdf.clone(), page_count));
    PdfLoadOutcome {
        result: Ok((Book::Pdf { pdf, page_count }, request.path.clone())),
        #[cfg(debug_assertions)]
        parse_completed: true,
        #[cfg(debug_assertions)]
        parse_succeeded: true,
        #[cfg(debug_assertions)]
        cache_inserted,
    }
}

/// 把壓縮檔裡的圖片逐張寫到暫存資料夾。
/// 暫存資料夾由 tempfile 建立（名稱隨機、不可預測），Extractor 或 Book 被丟棄時會自動刪除。
struct Extractor<'a> {
    dir: Option<tempfile::TempDir>,
    items: Vec<(String, PathBuf)>,
    total_bytes: u64,
    progress: Option<&'a Sender<LoadMsg>>,
    cancel: Option<&'a AtomicBool>,
}

impl<'a> Extractor<'a> {
    fn new(
        progress: Option<&'a Sender<LoadMsg>>,
        cancel: Option<&'a AtomicBool>,
    ) -> Result<Self, String> {
        let dir = tempfile::Builder::new()
            .prefix("RY_MangaReader-")
            .tempdir()
            .map_err(|e| format!("無法建立暫存資料夾：{e}"))?;
        Ok(Extractor {
            dir: Some(dir),
            items: Vec::new(),
            total_bytes: 0,
            progress,
            cancel,
        })
    }

    /// 使用者關閉了這本書或改開別的檔案時，會要求中止解壓縮
    fn cancelled(&self) -> bool {
        self.cancel.map(|c| c.load(SeqCst)).unwrap_or(false)
    }

    fn add(&mut self, name: &str, data: &[u8]) -> Result<(), String> {
        if self.cancelled() {
            return Err("已取消".to_string());
        }
        // 防止壓縮炸彈：限制張數、單張大小與總大小
        if self.items.len() >= MAX_EXTRACT_FILES {
            return Err("壓縮檔內的圖片數量太多，已停止".to_string());
        }
        let len = data.len() as u64;
        let total_after = self
            .total_bytes
            .checked_add(len)
            .filter(|n| *n <= MAX_EXTRACT_TOTAL);
        if len > MAX_ENTRY_BYTES || total_after.is_none() {
            return Err("壓縮檔解壓縮後太大，已停止".to_string());
        }
        let ext = Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("img")
            .to_ascii_lowercase();
        let Some(dir) = self.dir.as_ref() else {
            return Err("內部錯誤：暫存資料夾不存在".to_string());
        };
        let file = dir.path().join(format!("{:05}.{}", self.items.len(), ext));
        std::fs::write(&file, data).map_err(|e| format!("寫入暫存檔失敗：{e}"))?;
        self.total_bytes = total_after.unwrap_or(self.total_bytes);
        self.items.push((name.to_string(), file));
        if let Some(tx) = self.progress {
            let _ = tx.send(LoadMsg::Progress(self.items.len()));
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<Book, String> {
        if self.items.is_empty() {
            return Err("這個壓縮檔裡沒有支援的圖片".to_string());
        }
        let Some(dir) = self.dir.take() else {
            return Err("內部錯誤：暫存資料夾不存在".to_string());
        };
        let mut items = std::mem::take(&mut self.items);
        items.sort_by(|a, b| natural_cmp(&a.0, &b.0));
        let names: Vec<String> = items.iter().map(|i| i.0.clone()).collect();
        let files: Vec<PathBuf> = items.into_iter().map(|i| i.1).collect();
        Ok(Book::Extracted {
            files,
            names,
            _dir: dir,
        })
    }
}

/// 解開 RAR / 7z。這兩種格式多半是「固態壓縮」，無法直接跳到第 N 張，
/// 所以一次全部解出來。
fn open_7z(path: &Path) -> Result<sevenz_rust2::ArchiveReader<File>, String> {
    let file = File::open(path).map_err(|e| format!("無法讀取 7z：{e}"))?;
    let mut reader = sevenz_rust2::ArchiveReader::new_with_memory_limit(
        file,
        sevenz_rust2::Password::empty(),
        MAX_7Z_MEMORY_KB,
    )
    .map_err(|e| format!("無法讀取 7z：{e}"))?;
    // 一定要單執行緒：多執行緒的 LZMA2 解碼器會先把「一整段可獨立解壓的壓縮資料」整個讀進記憶體，
    // 而 7-Zip 一般壓出來的固態壓縮整包只有一段。2.7 GB 的 7z 因此要配置 5.4 GB 而直接中止（B-16）。
    // 單執行緒是邊讀邊解，記憶體只佔字典大小（受 MAX_7Z_MEMORY_KB 限制）。
    reader.set_thread_count(1);
    Ok(reader)
}

fn extract_archive(
    path: &Path,
    kind: ArcKind,
    progress: Option<&Sender<LoadMsg>>,
    cancel: Option<&AtomicBool>,
) -> Result<Book, String> {
    let mut ex = Extractor::new(progress, cancel)?;
    match kind {
        ArcKind::SevenZ => {
            let mut reader = open_7z(path)?;
            // 非固態壓縮：每個檔案各自一個區塊，不顯示的檔案（影片、PDF 等）可以整個區塊略過，
            // 完全不需要解壓縮；固態壓縮則只能讓套件讀過去（只花 CPU，不佔記憶體與磁碟）。
            let solid = reader.archive().is_solid;
            let mut failure: Option<String> = None;
            let mut entry_count = 0usize;
            let mut skipped_total = 0u64;
            reader
                .for_each_entries_with_decision(|entry, r| {
                    entry_count += 1;
                    if entry_count > MAX_ARCHIVE_ENTRIES {
                        failure = Some("壓縮檔項目數超過安全上限，已停止".to_string());
                        return Ok(sevenz_rust2::EntryDecision::Stop);
                    }
                    if ex.cancelled() {
                        failure = Some("已取消".to_string());
                        return Ok(sevenz_rust2::EntryDecision::Stop);
                    }
                    if entry.is_directory() {
                        return Ok(sevenz_rust2::EntryDecision::Continue);
                    }
                    if !is_image_name(entry.name()) {
                        // 不顯示的檔案：不論多大都直接略過，只累計宣告大小做總量保護
                        skipped_total = skipped_total.saturating_add(entry.size());
                        if skipped_total > MAX_SKIPPED_TOTAL {
                            failure = Some("壓縮檔裡不顯示的檔案總量太大，已停止".to_string());
                            return Ok(sevenz_rust2::EntryDecision::Stop);
                        }
                        return Ok(if solid {
                            sevenz_rust2::EntryDecision::Continue
                        } else {
                            sevenz_rust2::EntryDecision::SkipBlock
                        });
                    }
                    let mut buf = Vec::new();
                    r.take(MAX_ENTRY_BYTES + 1).read_to_end(&mut buf)?;
                    if let Err(e) = ex.add(entry.name(), &buf) {
                        failure = Some(e);
                        return Ok(sevenz_rust2::EntryDecision::Stop);
                    }
                    Ok(sevenz_rust2::EntryDecision::Continue)
                })
                .map_err(|e| format!("解壓縮 7z 失敗：{e}"))?;
            if let Some(e) = failure {
                return Err(e);
            }
        }
        ArcKind::Rar => {
            let mut archive = unrar::Archive::new(path)
                .open_for_processing()
                .map_err(|e| format!("無法讀取 RAR：{e}"))?;
            let mut entry_count = 0usize;
            let mut skipped_total = 0u64;
            loop {
                if ex.cancelled() {
                    return Err("已取消".to_string());
                }
                let header = match archive
                    .read_header()
                    .map_err(|e| format!("讀取 RAR 失敗：{e}"))?
                {
                    Some(h) => h,
                    None => break,
                };
                entry_count += 1;
                if entry_count > MAX_ARCHIVE_ENTRIES {
                    return Err("壓縮檔項目數超過安全上限，已停止".to_string());
                }
                let name = header.entry().filename.to_string_lossy().to_string();
                let is_file = header.entry().is_file();
                let unpacked_size = header.entry().unpacked_size;
                let want = is_file && is_image_name(&name) && unpacked_size <= MAX_ENTRY_BYTES;
                archive = if want {
                    let (data, rest) =
                        header.read().map_err(|e| format!("解壓縮 RAR 失敗：{e}"))?;
                    ex.add(&name, &data)?;
                    rest
                } else {
                    if is_file {
                        if is_image_name(&name) {
                            // 圖片但單張超過上限：維持原本的保護，整本停止
                            return Err("壓縮檔的單一項目超過安全上限，已停止".to_string());
                        }
                        // 不顯示的檔案（影片、PDF 等）：不論多大都略過，只累計宣告大小做總量保護
                        skipped_total = skipped_total.saturating_add(unpacked_size);
                        if skipped_total > MAX_SKIPPED_TOTAL {
                            return Err("壓縮檔裡不顯示的檔案總量太大，已停止".to_string());
                        }
                    }
                    header.skip().map_err(|e| format!("讀取 RAR 失敗：{e}"))?
                };
            }
        }
        ArcKind::Zip => return Err("內部錯誤：ZIP 不需要解壓縮到暫存".to_string()),
    }
    ex.finish()
}

impl Book {
    /// 回傳 (書, 實際開啟的路徑, 起始頁)。
    /// 如果使用者打開的是單張圖片，會改開它所在的資料夾並跳到那一張。
    fn open(path: &Path, spec: SortSpec) -> Result<(Book, PathBuf, Option<usize>), String> {
        if path.is_dir() {
            let files = list_images(path, spec)?;
            return Ok((Book::Folder { files }, path.to_path_buf(), None));
        }

        if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        {
            let bytes = read_file_limited_to(path, MAX_PDF_BYTES)?;
            let pdf = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                hayro::hayro_syntax::Pdf::new(bytes)
            }))
            .map_err(|_| "PDF 檔案損毀，讀取時發生錯誤".to_string())?
            .map_err(|e| format!("無法讀取 PDF：{e:?}"))?;
            let page_count = pdf.pages().iter().take(PDF_MAX_PAGES + 1).count();
            if page_count == 0 {
                return Err("PDF 裡沒有可讀取的頁面".to_string());
            }
            if page_count > PDF_MAX_PAGES {
                return Err("PDF 頁數超過安全上限，已停止".to_string());
            }
            return Ok((
                Book::Pdf {
                    pdf: Arc::new(pdf),
                    page_count,
                },
                path.to_path_buf(),
                None,
            ));
        }

        match detect_archive(path) {
            Some(ArcKind::Zip) => {
                let file = File::open(path).map_err(|e| format!("無法開啟檔案：{e}"))?;
                let mut archive =
                    zip::ZipArchive::new(file).map_err(|e| format!("無法讀取 ZIP：{e}"))?;
                if archive.len() > MAX_ARCHIVE_ENTRIES {
                    return Err("壓縮檔項目數超過安全上限，已停止".to_string());
                }
                let mut entries: Vec<(usize, String)> = Vec::new();
                let mut skipped_entries = 0;
                let mut raw_names: Vec<(usize, Vec<u8>)> = Vec::new();
                let has_duplicate_names = archive.has_duplicate_names();
                for i in 0..archive.len() {
                    // 逐項檢查標頭；單一項目損毀時略過它，繼續讀取其他項目。
                    let entry = if has_duplicate_names {
                        // 重複名稱會觸發 zip 套件的全檔拒絕；此程式只讀取、不解壓到名稱路徑，
                        // 因此仍逐項讀取，讓其他有效項目可用。
                        archive.by_index(i)
                    } else {
                        archive.by_index_with_options(
                            i,
                            zip::read::ZipReadOptions::new().enforce_header_consistency(true),
                        )
                    };
                    let f = match entry {
                        Ok(f) => f,
                        Err(_) => {
                            skipped_entries += 1;
                            continue;
                        }
                    };
                    if f.is_dir() {
                        continue;
                    }
                    raw_names.push((i, f.name_raw().to_vec()));
                }
                // 同一個壓縮檔的舊式檔名通常用同一種編碼，整包一起判斷
                let legacy_raws: Vec<&[u8]> = raw_names
                    .iter()
                    .filter(|(_, raw)| std::str::from_utf8(raw).is_err())
                    .map(|(_, raw)| raw.as_slice())
                    .collect();
                let legacy = if legacy_raws.is_empty() {
                    LegacyEnc::Big5
                } else {
                    detect_legacy_name_encoding(&legacy_raws)
                };
                for (i, raw) in &raw_names {
                    let name = decode_name_with(raw, legacy);
                    if is_image_name(&name) && !name.contains("__MACOSX") {
                        if entries.len() >= MAX_EXTRACT_FILES {
                            return Err("壓縮檔圖片數量超過安全上限，已停止".to_string());
                        }
                        entries.push((*i, name));
                    }
                }
                if entries.is_empty() {
                    return Err("這個壓縮檔裡沒有支援的圖片".to_string());
                }
                entries.sort_by(|a, b| natural_cmp(&a.1, &b.1));
                Ok((
                    Book::Zip {
                        archive,
                        entries,
                        skipped_entries,
                    },
                    path.to_path_buf(),
                    None,
                ))
            }
            Some(k) => {
                // RAR / 7z（App 會改走背景執行緒；這裡是同步的備用路徑）
                let book = extract_archive(path, k, None, None)?;
                Ok((book, path.to_path_buf(), None))
            }
            None if path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| matches!(e.to_ascii_lowercase().as_str(), "lzh" | "cab" | "tar"))
                .unwrap_or(false) =>
            {
                Err("目前不支援這種壓縮格式，請先轉成 ZIP / CBZ".to_string())
            }
            None if is_image_name(&path.to_string_lossy()) => {
                let dir = match path.parent() {
                    Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
                    _ => PathBuf::from("."),
                };
                let files = list_images(&dir, spec)?;
                let start = files.iter().position(|f| f.file_name() == path.file_name());
                Ok((Book::Folder { files }, dir, start))
            }
            None => Err("不支援的檔案格式".to_string()),
        }
    }

    fn len(&self) -> usize {
        match self {
            Book::Folder { files } => files.len(),
            Book::Zip { entries, .. } => entries.len(),
            Book::Extracted { files, .. } => files.len(),
            Book::Pdf { page_count, .. } => *page_count,
        }
    }

    fn name(&self, i: usize) -> String {
        match self {
            Book::Folder { files } => files[i]
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
            Book::Zip { entries, .. } => entries[i].1.clone(),
            Book::Extracted { names, .. } => names[i].clone(),
            Book::Pdf { .. } => format!("Page {}", i + 1),
        }
    }

    /// 第 i 頁的來源（交給背景執行緒去讀檔 / 解壓縮）
    fn page_source(&self, i: usize, book_path: Option<&Path>) -> Result<PageSource, String> {
        match self {
            Book::Folder { files } | Book::Extracted { files, .. } => files
                .get(i)
                .cloned()
                .map(PageSource::File)
                .ok_or_else(|| "頁碼超出範圍".to_string()),
            Book::Zip { entries, .. } => {
                let (index, _) = entries.get(i).ok_or_else(|| "頁碼超出範圍".to_string())?;
                let path = book_path.ok_or_else(|| "找不到壓縮檔路徑".to_string())?;
                Ok(PageSource::ZipEntry {
                    path: path.to_path_buf(),
                    index: *index,
                })
            }
            Book::Pdf { pdf, page_count } => {
                if i >= *page_count {
                    return Err("頁碼超出範圍".to_string());
                }
                Ok(PageSource::PdfPage {
                    pdf: pdf.clone(),
                    index: i,
                })
            }
        }
    }

    fn read(&mut self, i: usize) -> Result<Vec<u8>, String> {
        match self {
            Book::Folder { files } => read_file_limited(&files[i]),
            Book::Extracted { files, .. } => read_file_limited(&files[i]),
            Book::Zip {
                archive, entries, ..
            } => read_zip_file(archive, entries[i].0),
            Book::Pdf { .. } => Err("PDF 頁面不是圖片檔案".to_string()),
        }
    }
}

// ───────────────────────── 縮圖（背景執行緒） ─────────────────────────

/// 後進先出的工作佇列：最新要求的（也就是畫面上現在看得到的）縮圖先處理，
/// 快速捲動時不會把時間浪費在早就捲過去的項目上
struct JobQueue<T> {
    items: Mutex<Vec<T>>,
    wake: std::sync::Condvar,
}

impl<T> JobQueue<T> {
    fn new() -> Self {
        JobQueue {
            items: Mutex::new(Vec::new()),
            wake: std::sync::Condvar::new(),
        }
    }

    /// 放入工作；超過 cap 時丟掉最舊的並回傳，讓呼叫端知道哪些沒被處理
    fn push(&self, job: T, cap: usize) -> Vec<T> {
        let mut dropped = Vec::new();
        if let Ok(mut g) = self.items.lock() {
            g.push(job);
            if g.len() > cap {
                let extra = g.len() - cap;
                dropped = g.drain(..extra).collect();
            }
        }
        self.wake.notify_one();
        dropped
    }

    fn clear(&self) {
        if let Ok(mut g) = self.items.lock() {
            g.clear();
        }
    }

    /// 取出最新的一個工作；沒有的話就等
    fn pop(&self) -> Option<T> {
        let mut g = self.items.lock().ok()?;
        loop {
            if let Some(job) = g.pop() {
                return Some(job);
            }
            g = self.wake.wait(g).ok()?;
        }
    }
}

/// 資料夾裡依檔名排序的第一張圖片：只走一遍目錄，不排序、也不讀每個檔案的中繼資料
fn first_image_in_dir(dir: &Path) -> Option<PathBuf> {
    let rd = std::fs::read_dir(dir).ok()?;
    let mut best: Option<(String, PathBuf)> = None;
    for e in rd.flatten() {
        let fname = e.file_name();
        let name = fname.to_string_lossy();
        if !is_image_name(&name) {
            continue;
        }
        if !e.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let better = match &best {
            Some((b, _)) => natural_cmp(&name, b) == Ordering::Less,
            None => true,
        };
        if better {
            best = Some((name.to_string(), e.path()));
        }
    }
    best.map(|(_, p)| p)
}

struct ThumbJob {
    path: PathBuf,
    gen: u64,
}

struct ThumbResult {
    path: PathBuf,
    gen: u64,
    image: Option<egui::ColorImage>,
}

enum Thumb {
    Pending,
    Ready(egui::TextureHandle),
    Failed,
}

/// 固定演算法（FNV-1a 64 位元）的雜湊，用來算縮圖快取檔名。
/// 標準函式庫的 `DefaultHasher` 不保證跨 Rust 版本結果相同，升級工具鏈後整個快取會失效。
struct StableHasher(u64);

impl StableHasher {
    fn new() -> Self {
        StableHasher(0xcbf2_9ce4_8422_2325)
    }
}

impl Hasher for StableHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

/// 縮圖磁碟快取：每筆只存 256px RGBA 縮圖，採來源路徑、大小和修改時間判定是否過期。
#[derive(Clone)]
struct ThumbnailDiskCache {
    directory: PathBuf,
    lock: Arc<Mutex<()>>,
    generation: Arc<AtomicU64>,
    /// 目前快取資料夾的總大小（位元組）。`u64::MAX` 表示還不知道，下次存檔時掃描一次目錄來取得。
    tracked_bytes: Arc<AtomicU64>,
}

impl ThumbnailDiskCache {
    fn new() -> Self {
        #[cfg(target_os = "macos")]
        let base = std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| home.join("Library").join("Caches"))
            .unwrap_or_else(std::env::temp_dir);
        #[cfg(not(target_os = "macos"))]
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("XDG_CACHE_HOME")
                    .map(PathBuf::from)
                    .or_else(|| {
                        std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache"))
                    })
            })
            .unwrap_or_else(std::env::temp_dir);
        Self {
            directory: base.join("RY_MangaReader").join("thumbnail_cache"),
            lock: Arc::new(Mutex::new(())),
            generation: Arc::new(AtomicU64::new(0)),
            tracked_bytes: Arc::new(AtomicU64::new(u64::MAX)),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn source_key_path(path: &Path) -> Option<PathBuf> {
        let source = if path.is_dir() {
            first_image_in_dir(path)?
        } else {
            path.to_path_buf()
        };
        Some(std::fs::canonicalize(&source).unwrap_or(source))
    }

    fn cache_file(&self, path: &Path) -> Option<PathBuf> {
        let source = Self::source_key_path(path)?;
        let metadata = std::fs::metadata(&source).ok()?;
        let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        let mut hasher = StableHasher::new();
        hasher.write(source.to_string_lossy().as_bytes());
        hasher.write(&metadata.len().to_le_bytes());
        hasher.write(&modified.as_secs().to_le_bytes());
        hasher.write(&modified.subsec_nanos().to_le_bytes());
        hasher.write(&THUMB_GEN_SIDE.to_le_bytes());
        hasher.write(THUMB_CACHE_MAGIC);
        Some(self.directory.join(format!("{:016x}.bin", hasher.finish())))
    }

    fn load(&self, path: &Path) -> Option<egui::ColorImage> {
        let _guard = self.lock();
        let file = self.cache_file(path)?;
        match read_thumbnail_cache(&file) {
            Some(image) => {
                touch_thumbnail_cache(&file, SystemTime::now());
                Some(image)
            }
            None => {
                // 損壞或格式不符的快取刪除後照常重建，不影響來源檔案。
                let _ = std::fs::remove_file(file);
                None
            }
        }
    }

    fn save(&self, source: &Path, image: &egui::ColorImage, generation: u64) {
        if self.generation.load(SeqCst) != generation
            || image.size.is_empty()
            || image.size[0] == 0
            || image.size[1] == 0
            || image.size[0] > THUMB_GEN_SIDE as usize
            || image.size[1] > THUMB_GEN_SIDE as usize
        {
            return;
        }
        let Some(target) = self.cache_file(source) else {
            return;
        };
        let mut bytes = Vec::with_capacity(
            THUMB_CACHE_HEADER_BYTES as usize + image.pixels.len().saturating_mul(4),
        );
        bytes.extend_from_slice(THUMB_CACHE_MAGIC);
        bytes.extend_from_slice(&(image.size[0] as u32).to_le_bytes());
        bytes.extend_from_slice(&(image.size[1] as u32).to_le_bytes());
        for pixel in &image.pixels {
            // ColorImage 內部是預乘 alpha；讀回時會用 from_rgba_unmultiplied，所以這裡要存未預乘值
            bytes.extend_from_slice(&pixel.to_srgba_unmultiplied());
        }
        if bytes.len() as u64 > THUMB_CACHE_MAX_FILE_BYTES
            || bytes.len() as u64 > THUMB_DISK_CACHE_LIMIT
        {
            return;
        }

        let _guard = self.lock();
        if self.generation.load(SeqCst) != generation
            || std::fs::create_dir_all(&self.directory).is_err()
        {
            return;
        }
        let new_size = bytes.len() as u64;
        let mut tracked = self.tracked_bytes.load(SeqCst);
        if tracked == u64::MAX || tracked.saturating_add(new_size) > THUMB_DISK_CACHE_LIMIT {
            // 只有第一次（還不知道總量）或快取快滿了才掃描目錄；平常存一張縮圖不再碰整個目錄
            let mut total = 0_u64;
            if !make_room_for_thumbnail(&self.directory, &target, new_size, &mut total) {
                return;
            }
            tracked = total;
        }
        // Persist atomically so interruption cannot leave a partially written valid cache file.
        let Ok(mut temp) = tempfile::NamedTempFile::new_in(&self.directory) else {
            return;
        };
        if temp.write_all(&bytes).is_err() {
            return;
        }
        if temp.persist(&target).is_ok() {
            self.tracked_bytes
                .store(tracked.saturating_add(new_size), SeqCst);
        }
    }

    fn clear(&self) -> Result<usize, String> {
        let _guard = self.lock();
        self.generation.fetch_add(1, SeqCst);
        self.tracked_bytes.store(u64::MAX, SeqCst);
        let entries = match std::fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error.to_string()),
        };
        let mut removed = 0;
        let mut failed = false;
        for entry in entries.flatten() {
            if entry
                .file_type()
                .map(|kind| kind.is_file())
                .unwrap_or(false)
            {
                match std::fs::remove_file(entry.path()) {
                    Ok(()) => removed += 1,
                    Err(_) => failed = true,
                }
            }
        }
        if failed {
            Err("部分縮圖快取檔無法刪除".to_string())
        } else {
            Ok(removed)
        }
    }

    fn usage(&self) -> (usize, u64) {
        let _guard = self.lock();
        let Ok(entries) = std::fs::read_dir(&self.directory) else {
            return (0, 0);
        };
        entries
            .flatten()
            .filter_map(|entry| {
                (entry.path().extension().and_then(|ext| ext.to_str()) == Some("bin"))
                    .then(|| entry.metadata().ok().map(|metadata| metadata.len()))
                    .flatten()
            })
            .fold((0, 0_u64), |(count, bytes), size| {
                (count + 1, bytes.saturating_add(size))
            })
    }
}

fn read_thumbnail_cache(path: &Path) -> Option<egui::ColorImage> {
    let metadata = std::fs::metadata(path).ok()?;
    if metadata.len() < THUMB_CACHE_HEADER_BYTES || metadata.len() > THUMB_CACHE_MAX_FILE_BYTES {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    if data.get(..8)? != THUMB_CACHE_MAGIC {
        return None;
    }
    let width = u32::from_le_bytes(data.get(8..12)?.try_into().ok()?) as usize;
    let height = u32::from_le_bytes(data.get(12..16)?.try_into().ok()?) as usize;
    let rgba_len = width.checked_mul(height)?.checked_mul(4)?;
    if width == 0
        || height == 0
        || width > THUMB_GEN_SIDE as usize
        || height > THUMB_GEN_SIDE as usize
        || data.len() != THUMB_CACHE_HEADER_BYTES as usize + rgba_len
    {
        return None;
    }
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [width, height],
        &data[THUMB_CACHE_HEADER_BYTES as usize..],
    ))
}

/// 縮圖快取被讀到時更新修改時間，讓 `make_room_for_thumbnail`「依修改時間由舊到新刪除」
/// 變成真正的「最久沒用的先刪」（LRU）。一小時內已更新過就不再寫，避免捲動縮圖時大量寫入磁碟。
const THUMB_TOUCH_INTERVAL: Duration = Duration::from_secs(3600);

fn touch_thumbnail_cache(path: &Path, now: SystemTime) {
    let Ok(metadata) = std::fs::metadata(path) else {
        return;
    };
    let recently_touched = metadata
        .modified()
        .ok()
        .and_then(|modified| now.duration_since(modified).ok())
        .is_some_and(|age| age < THUMB_TOUCH_INTERVAL);
    if recently_touched {
        return;
    }
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(now);
    }
}

/// 掃描快取資料夾；必要時由舊到新刪檔，直到放得下 `new_size`。
/// `total_out` 會寫入處理後（不含 `target`）快取資料夾剩下的總大小。
fn make_room_for_thumbnail(
    directory: &Path,
    target: &Path,
    new_size: u64,
    total_out: &mut u64,
) -> bool {
    make_room_with_limit(
        directory,
        target,
        new_size,
        THUMB_DISK_CACHE_LIMIT,
        total_out,
    )
}

/// `make_room_for_thumbnail` 的本體；上限另外傳入，測試時才能用很小的上限驗證淘汰順序。
fn make_room_with_limit(
    directory: &Path,
    target: &Path,
    new_size: u64,
    limit: u64,
    total_out: &mut u64,
) -> bool {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return false;
    };
    let mut files: Vec<(SystemTime, PathBuf, u64)> = Vec::new();
    let mut total = 0_u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if path == target || path.extension().and_then(|ext| ext.to_str()) != Some("bin") {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        total = total.saturating_add(metadata.len());
        files.push((
            metadata.modified().unwrap_or(UNIX_EPOCH),
            path,
            metadata.len(),
        ));
    }
    *total_out = total;
    if total.saturating_add(new_size) <= limit {
        return true;
    }
    files.sort_by_key(|(modified, _, _)| *modified);
    for (_, path, size) in files {
        if std::fs::remove_file(path).is_ok() {
            total = total.saturating_sub(size);
            *total_out = total;
            if total.saturating_add(new_size) <= limit {
                return true;
            }
        }
    }
    false
}

/// RAR / 7z：只讀出壓縮檔裡「閱讀時的第一頁」圖片（和開書時相同的自然排序），不需要整包解壓縮。
/// 先只讀項目清單找出第一張圖片的名稱，再只取出那一張；不顯示的大型檔案（影片等）不會造成失敗。
fn archive_first_image(path: &Path, kind: ArcKind) -> Option<Vec<u8>> {
    match kind {
        ArcKind::SevenZ => {
            let mut reader = open_7z(path).ok()?;
            let target = {
                let archive = reader.archive();
                if archive.files.len() > MAX_ARCHIVE_ENTRIES {
                    return None;
                }
                archive
                    .files
                    .iter()
                    .filter(|e| !e.is_directory() && is_image_name(e.name()))
                    .map(|e| e.name().to_string())
                    .min_by(|a, b| natural_cmp(a, b))?
            };
            let solid = reader.archive().is_solid;
            let mut found: Option<Vec<u8>> = None;
            let mut scanned = 0_u64;
            let _ = reader.for_each_entries_with_decision(|entry, r| {
                if entry.is_directory() {
                    return Ok(sevenz_rust2::EntryDecision::Continue);
                }
                if entry.name() != target {
                    // 不是封面：非固態壓縮整個區塊略過；固態壓縮只能讀過去，所以限制總量
                    scanned = scanned.saturating_add(entry.size());
                    if scanned > MAX_EXTRACT_TOTAL {
                        return Ok(sevenz_rust2::EntryDecision::Stop);
                    }
                    return Ok(if solid {
                        sevenz_rust2::EntryDecision::Continue
                    } else {
                        sevenz_rust2::EntryDecision::SkipBlock
                    });
                }
                let mut buf = Vec::new();
                r.take(MAX_ENTRY_BYTES + 1).read_to_end(&mut buf)?;
                if buf.len() as u64 <= MAX_ENTRY_BYTES {
                    found = Some(buf);
                }
                Ok(sevenz_rust2::EntryDecision::Stop)
            });
            found
        }
        ArcKind::Rar => {
            // 先用「列表模式」只讀標頭（不解壓縮），找出閱讀時的第一張圖片
            let target = {
                let listing = unrar::Archive::new(path).open_for_listing().ok()?;
                let mut names: Vec<String> = Vec::new();
                for (index, header) in listing.enumerate() {
                    if index >= MAX_ARCHIVE_ENTRIES {
                        return None;
                    }
                    let header = header.ok()?;
                    if header.is_file() {
                        let name = header.filename.to_string_lossy().to_string();
                        if is_image_name(&name) {
                            names.push(name);
                        }
                    }
                }
                names.into_iter().min_by(|a, b| natural_cmp(a, b))?
            };
            let mut archive = unrar::Archive::new(path).open_for_processing().ok()?;
            let mut entry_count = 0usize;
            loop {
                let header = archive.read_header().ok()??;
                entry_count += 1;
                if entry_count > MAX_ARCHIVE_ENTRIES {
                    return None;
                }
                let name = header.entry().filename.to_string_lossy().to_string();
                let unpacked_size = header.entry().unpacked_size;
                if header.entry().is_file() && name == target {
                    if unpacked_size > MAX_ENTRY_BYTES {
                        return None;
                    }
                    let (data, _rest) = header.read().ok()?;
                    return Some(data);
                }
                archive = header.skip().ok()?;
            }
        }
        ArcKind::Zip => None,
    }
}

/// 圖片檔直接縮；影片取第一個影格；ZIP / RAR / 7z / 資料夾取裡面第一張當封面
fn make_thumb(path: &Path) -> Option<egui::ColorImage> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !path.is_dir() && VIDEO_EXTS.contains(&ext.as_str()) {
        return make_video_thumb(path);
    }
    if !path.is_dir() && document::DOCUMENT_EXTS.contains(&ext.as_str()) {
        return None; // 文件沒有縮圖，畫面顯示副檔名
    }
    if ext == "pdf" {
        // 和開啟 PDF 用同一個上限；超過一般上限的大檔一次只處理一個，
        // 避免兩個縮圖執行緒同時把兩份數百 MB 的 PDF 讀進記憶體
        static LARGE_PDF_THUMB: Mutex<()> = Mutex::new(());
        let large = std::fs::metadata(path).ok()?.len() > MAX_ENTRY_BYTES;
        let _large_guard = large.then(|| {
            LARGE_PDF_THUMB
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        });
        let bytes = read_file_limited_to(path, MAX_PDF_BYTES).ok()?;
        let pdf = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            hayro::hayro_syntax::Pdf::new(bytes)
        }))
        .ok()?
        .ok()?;
        let page = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            render_pdf_page(&pdf, 0, THUMB_GEN_SIDE)
        }))
        .ok()?
        .ok()?;
        let rgba: Vec<u8> = page.pixels.iter().flat_map(|p| p.to_array()).collect();
        let image = image::RgbaImage::from_raw(page.size[0] as u32, page.size[1] as u32, rgba)?;
        let thumb =
            image::DynamicImage::ImageRgba8(image).thumbnail(THUMB_GEN_SIDE, THUMB_GEN_SIDE);
        let rgba = thumb.into_rgba8();
        return Some(egui::ColorImage::from_rgba_unmultiplied(
            [rgba.width() as usize, rgba.height() as usize],
            rgba.as_raw(),
        ));
    }
    let bytes = if path.is_dir() {
        // 資料夾：用裡面第一張圖當縮圖
        read_file_limited(&first_image_in_dir(path)?).ok()?
    } else if IMAGE_EXTS.contains(&ext.as_str()) {
        read_file_limited(path).ok()?
    } else {
        match detect_archive(path) {
            Some(ArcKind::Zip) => {
                // ZIP 取排序後的第一張
                let spec = SortSpec {
                    key: SortKey::Name,
                    asc: true,
                };
                let (mut book, _, _) = Book::open(path, spec).ok()?;
                book.read(0).ok()?
            }
            Some(kind) => archive_first_image(path, kind)?,
            None => return None,
        }
    };
    let img = decode_dynamic(&bytes).ok()?;
    let img = img.thumbnail(THUMB_GEN_SIDE, THUMB_GEN_SIDE);
    let rgba = img.into_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(
        size,
        rgba.as_raw(),
    ))
}

/// 用 FFmpeg（內建的 dav1d）解 AVIF 靜態圖。不另外引入 AVIF 解碼套件，避免程式裡有兩份 AV1 解碼器。
/// FFmpeg 只能開檔案，所以先寫到暫存檔（自動刪除）。Alpha 存在另一個輔助串流，這裡不處理，結果是不透明的圖。
fn decode_avif(bytes: &[u8]) -> Result<image::RgbaImage, String> {
    const AVIF_FAILED: &str = "AVIF 檔案損毀或不支援";
    // [video-safety] FFmpeg 的解碼器遇到惡意檔案可能出錯；呼叫端（頁面 / 縮圖）已包了 catch_unwind
    ffmpeg::init().map_err(|_| AVIF_FAILED.to_string())?;
    if ffmpeg::decoder::find_by_name("libdav1d").is_none()
        && ffmpeg::decoder::find_by_name("libaom-av1").is_none()
    {
        return Err(AVIF_FAILED.to_string());
    }
    let mut tmp = tempfile::Builder::new()
        .suffix(".avif")
        .tempfile()
        .map_err(|e| e.to_string())?;
    tmp.write_all(bytes).map_err(|e| e.to_string())?;
    tmp.flush().map_err(|e| e.to_string())?;
    let mut input = ffmpeg::format::input(&tmp.path()).map_err(|_| AVIF_FAILED.to_string())?;
    let stream = input
        .streams()
        .best(ffmpeg::media::Type::Video)
        .ok_or_else(|| AVIF_FAILED.to_string())?;
    let stream_index = stream.index();
    let mut decoder = ffmpeg::codec::context::Context::from_parameters(stream.parameters())
        .and_then(|c| c.decoder().video())
        .map_err(|_| AVIF_FAILED.to_string())?;
    let too_large = |w: u32, h: u32| {
        w > MAX_DECODE_SIDE || h > MAX_DECODE_SIDE || w as u64 * h as u64 > MAX_DECODE_PIXELS
    };
    if too_large(decoder.width(), decoder.height()) {
        return Err(format!(
            "圖片尺寸過大（{}×{}），已略過",
            decoder.width(),
            decoder.height()
        ));
    }
    let mut decoded = ffmpeg::frame::Video::empty();
    let mut got = false;
    for packet_result in input.packets() {
        let Ok((stream, packet)) = packet_result else {
            continue;
        };
        if stream.index() != stream_index {
            continue;
        }
        if decoder.send_packet(&packet).is_err() {
            break;
        }
        if decoder.receive_frame(&mut decoded).is_ok() {
            got = true;
            break;
        }
    }
    if !got {
        // 單張圖片只有一個封包，解碼器可能要等送出結尾才吐出畫格
        let _ = decoder.send_eof();
        got = decoder.receive_frame(&mut decoded).is_ok();
    }
    let (w, h) = (decoded.width(), decoded.height());
    if !got || w == 0 || h == 0 {
        return Err(AVIF_FAILED.to_string());
    }
    if too_large(w, h) {
        return Err(format!("圖片尺寸過大（{w}×{h}），已略過"));
    }
    let mut scaler = ffmpeg::software::scaling::context::Context::get(
        decoded.format(),
        w,
        h,
        ffmpeg::format::Pixel::RGBA,
        w,
        h,
        ffmpeg::software::scaling::flag::Flags::BILINEAR,
    )
    .map_err(|_| AVIF_FAILED.to_string())?;
    let mut rgba = ffmpeg::frame::Video::empty();
    scaler
        .run(&decoded, &mut rgba)
        .map_err(|_| AVIF_FAILED.to_string())?;
    let (w, h) = (rgba.width() as usize, rgba.height() as usize);
    let stride = rgba.stride(0);
    let plane = rgba.data(0);
    let mut pixels = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = plane
            .get(y * stride..y * stride + w * 4)
            .ok_or_else(|| AVIF_FAILED.to_string())?;
        pixels.extend_from_slice(row);
    }
    image::RgbaImage::from_raw(w as u32, h as u32, pixels).ok_or_else(|| AVIF_FAILED.to_string())
}

/// 用 FFmpeg 解出影片第一個畫格作為預覽縮圖；損毀或不支援的影片只顯示通用圖示。
fn make_video_thumb(path: &Path) -> Option<egui::ColorImage> {
    ffmpeg::init().ok()?;
    let mut input = ffmpeg::format::input(&path).ok()?;
    let stream = input.streams().best(ffmpeg::media::Type::Video)?;
    let stream_index = stream.index();
    let params = stream.parameters();
    // 沒有 AV1 軟體解碼器時（內建的 AV1 解碼器只支援硬體加速），不要嘗試解碼，直接當作沒有縮圖
    if params.id() == ffmpeg::codec::Id::AV1
        && ffmpeg::decoder::find_by_name("libdav1d").is_none()
        && ffmpeg::decoder::find_by_name("libaom-av1").is_none()
    {
        return None;
    }
    let decoder = ffmpeg::codec::context::Context::from_parameters(params)
        .ok()?
        .decoder()
        .video()
        .ok()?;
    let width = decoder.width();
    let height = decoder.height();
    if width == 0 || height == 0 || (width as u64).saturating_mul(height as u64) > MAX_DECODE_PIXELS
    {
        return None;
    }
    let factor = (THUMB_GEN_SIDE as f64 / width as f64)
        .min(THUMB_GEN_SIDE as f64 / height as f64)
        .min(1.0);
    let thumb_width = ((width as f64 * factor).round() as u32).max(1);
    let thumb_height = ((height as f64 * factor).round() as u32).max(1);
    let mut scaler = ffmpeg::software::scaling::context::Context::get(
        decoder.format(),
        width,
        height,
        ffmpeg::format::Pixel::RGBA,
        thumb_width,
        thumb_height,
        ffmpeg::software::scaling::flag::Flags::BILINEAR,
    )
    .ok()?;
    let mut decoder = decoder;
    let mut decoded = ffmpeg::frame::Video::empty();
    let mut rgba = ffmpeg::frame::Video::empty();
    for packet_result in input.packets() {
        let Ok((stream, packet)) = packet_result else {
            continue;
        };

        if stream.index() != stream_index {
            continue;
        }
        decoder.send_packet(&packet).ok()?;
        if decoder.receive_frame(&mut decoded).is_ok() {
            scaler.run(&decoded, &mut rgba).ok()?;
            let (w, h) = (rgba.width() as usize, rgba.height() as usize);
            let stride = rgba.stride(0);
            let plane = rgba.data(0);
            let mut pixels = Vec::with_capacity(w.checked_mul(h)?.checked_mul(4)?);
            for y in 0..h {
                let start = y.checked_mul(stride)?;
                pixels.extend_from_slice(plane.get(start..start.checked_add(w.checked_mul(4)?)?)?);
            }
            return Some(egui::ColorImage::from_rgba_unmultiplied([w, h], &pixels));
        }
    }
    None
}

fn spawn_thumb_workers(
    ctx: egui::Context,
    gen: Arc<AtomicU64>,
    disk_cache: ThumbnailDiskCache,
) -> (Arc<JobQueue<ThumbJob>>, Receiver<ThumbResult>) {
    let queue: Arc<JobQueue<ThumbJob>> = Arc::new(JobQueue::new());
    let (res_tx, res_rx) = mpsc::channel::<ThumbResult>();
    for _ in 0..THUMB_WORKERS {
        let queue = queue.clone();
        let res_tx = res_tx.clone();
        let ctx = ctx.clone();
        let gen = gen.clone();
        let disk_cache = disk_cache.clone();
        std::thread::spawn(move || loop {
            let Some(job) = queue.pop() else {
                return;
            };
            if job.gen != gen.load(SeqCst) {
                continue; // 使用者已經切到別的資料夾，這個工作作廢
            }
            // 損毀的檔案造成 panic 時，只放棄這一張縮圖，不讓背景執行緒死掉
            let cache_generation = disk_cache.generation.load(SeqCst);
            let image = std::panic::catch_unwind(|| {
                disk_cache.load(&job.path).or_else(|| {
                    let image = make_thumb(&job.path);
                    if let Some(image) = &image {
                        disk_cache.save(&job.path, image, cache_generation);
                    }
                    image
                })
            })
            .unwrap_or(None);
            let sent = res_tx.send(ThumbResult {
                path: job.path,
                gen: job.gen,
                image,
            });
            if sent.is_err() {
                return;
            }
            ctx.request_repaint();
        });
    }
    (queue, res_rx)
}

// ───────────────────────── 資料夾樹 ─────────────────────────

struct TreeNode {
    name: String,
    path: PathBuf,
    children: Option<Vec<TreeNode>>,
    /// 子資料夾在背景讀取中（網路磁碟等讀很久的情況）
    loading: Option<Receiver<Vec<TreeNode>>>,
}

impl TreeNode {
    fn new(name: String, path: PathBuf) -> Self {
        TreeNode {
            name,
            path,
            children: None,
            loading: None,
        }
    }

    /// 展開時讀取子資料夾。和瀏覽資料夾一樣：先在背景讀，短時間內讀完就直接用，
    /// 讀不完就先顯示讀取中，之後每一幀檢查一次，展開慢速磁碟時畫面不會凍結。
    fn ensure_children(&mut self, ctx: &egui::Context) {
        if self.children.is_some() {
            return;
        }
        if self.loading.is_none() {
            let (tx, rx) = mpsc::channel();
            let path = self.path.clone();
            let ctx = ctx.clone();
            let spawned = std::thread::Builder::new()
                .name("tree-scan".to_string())
                .spawn(move || {
                    let children =
                        std::panic::catch_unwind(|| load_subdirs(&path)).unwrap_or_default();
                    if tx.send(children).is_ok() {
                        ctx.request_repaint();
                    }
                });
            if spawned.is_err() {
                self.children = Some(load_subdirs(&self.path));
                return;
            }
            match rx.recv_timeout(BROWSE_SCAN_SYNC_WAIT) {
                Ok(children) => {
                    self.children = Some(children);
                    return;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => self.loading = Some(rx),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.children = Some(Vec::new());
                    return;
                }
            }
        }
        if let Some(rx) = self.loading.as_ref() {
            match rx.try_recv() {
                Ok(children) => {
                    self.children = Some(children);
                    self.loading = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.children = Some(Vec::new());
                    self.loading = None;
                }
            }
        }
    }
}

#[cfg(windows)]
fn is_hidden(e: &std::fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    // 0x2 = 隱藏、0x4 = 系統
    e.metadata()
        .map(|m| m.file_attributes() & 0x6 != 0)
        .unwrap_or(false)
}

#[cfg(not(windows))]
fn is_hidden(e: &std::fs::DirEntry) -> bool {
    e.file_name().to_string_lossy().starts_with('.')
}

fn load_subdirs(dir: &Path) -> Vec<TreeNode> {
    let mut v: Vec<TreeNode> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| entry_is_dir(e) && !is_hidden(e))
                .map(|e| TreeNode::new(e.file_name().to_string_lossy().to_string(), e.path()))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    v
}

/// 樹狀清單的前幾個項目：使用者資料夾與常用資料夾（都在本機，很快）
/// 把檔案或資料夾移到 Windows 資源回收桶（不是永久刪除）。
#[cfg(windows)]
fn move_to_recycle_bin(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
        FOF_WANTNUKEWARNING, FO_DELETE, SHFILEOPSTRUCTW,
    };
    // SHFileOperationW 要求完整路徑
    let path = std::path::absolute(path).map_err(|e| e.to_string())?;
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    // 路徑超過 MAX_PATH（260 字元）時資源回收桶無法處理，系統會改成永久刪除，所以先擋下來
    if wide.len() >= 260 {
        return Err("路徑過長，無法移到資源回收桶".to_string());
    }
    // 路徑清單必須以「兩個 NUL」結尾
    wide.push(0);
    wide.push(0);
    // ALLOWUNDO＝移到資源回收桶；WANTNUKEWARNING＝如果這個檔案放不進資源回收桶
    // （例如太大、或在沒有資源回收桶的網路磁碟），要先警告，不能默默永久刪除
    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: wide.as_ptr(),
        fFlags: (FOF_ALLOWUNDO
            | FOF_NOCONFIRMATION
            | FOF_NOERRORUI
            | FOF_SILENT
            | FOF_WANTNUKEWARNING) as u16,
        ..Default::default()
    };
    // SAFETY: `wide` 活到呼叫結束且以兩個 NUL 結尾；`operation` 是完整初始化的結構。
    let code = unsafe { SHFileOperationW(&mut operation) };
    if code != 0 {
        return Err(format!("0x{code:X}"));
    }
    if operation.fAnyOperationsAborted != 0 {
        return Err("已取消".to_string());
    }
    Ok(())
}

/// macOS：把檔案移到垃圾桶。用系統的 NSFileManager，不需要 Finder 的「自動化」權限。
#[cfg(target_os = "macos")]
fn move_to_recycle_bin(path: &Path) -> Result<(), String> {
    use trash::macos::{DeleteMethod, TrashContextExtMacos};
    let mut context = trash::TrashContext::default();
    context.set_delete_method(DeleteMethod::NsFileManager);
    context.delete(path).map_err(|e| e.to_string())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn move_to_recycle_bin(_path: &Path) -> Result<(), String> {
    Err("目前只有 Windows 與 macOS 版支援移到資源回收桶".to_string())
}

/// 刪除成功的提示訊息前綴（Windows 叫「資源回收桶」，macOS 叫「垃圾桶」）
const MOVED_TO_BIN_PREFIX: &str = if cfg!(target_os = "macos") {
    "已移到垃圾桶："
} else {
    "已移到資源回收桶："
};

/// 貼上時選一個不會蓋掉現有檔案的目標路徑：同名就變成「名稱 (2).副檔名」。
fn unique_destination(dir: &Path, name: &std::ffi::OsStr, is_dir: bool) -> PathBuf {
    let candidate = dir.join(name);
    if std::fs::symlink_metadata(&candidate).is_err() {
        return candidate;
    }
    let (stem, ext) = if is_dir {
        (name.to_string_lossy().to_string(), String::new())
    } else {
        let path = Path::new(name);
        (
            path.file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default(),
            path.extension()
                .map(|e| format!(".{}", e.to_string_lossy()))
                .unwrap_or_default(),
        )
    };
    for n in 2..10_000 {
        let candidate = dir.join(format!("{stem} ({n}){ext}"));
        if std::fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    dir.join(format!("{stem} ({stamp}){ext}"))
}

/// 複製檔案或整個資料夾（資料夾內的捷徑／符號連結會略過，避免繞圈子）。
fn copy_path_recursive(source: &Path, destination: &Path, depth: usize) -> Result<(), String> {
    if depth > 64 {
        return Err("資料夾層數太深".to_string());
    }
    let metadata = std::fs::metadata(source).map_err(|e| e.to_string())?;
    if metadata.is_dir() {
        std::fs::create_dir(destination).map_err(|e| e.to_string())?;
        for entry in std::fs::read_dir(source).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            if kind.is_symlink() {
                continue;
            }
            copy_path_recursive(
                &entry.path(),
                &destination.join(entry.file_name()),
                depth + 1,
            )?;
        }
        Ok(())
    } else {
        std::fs::copy(source, destination)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// 把一個項目貼到 `dir`。回傳貼上後的路徑；剪下後貼回原本的資料夾等於沒有動作，回傳 `None`。
fn paste_one(source: &Path, mode: ClipMode, dir: &Path) -> Result<Option<PathBuf>, String> {
    let Some(name) = source.file_name().map(|n| n.to_os_string()) else {
        return Ok(None);
    };
    if std::fs::symlink_metadata(source).is_err() {
        return Err("來源已經不存在".to_string());
    }
    if mode == ClipMode::Cut && source.parent() == Some(dir) {
        return Ok(None);
    }
    let is_dir = source.is_dir();
    if is_dir && dir.starts_with(source) {
        return Err("不能把資料夾貼到它自己裡面".to_string());
    }
    let destination = unique_destination(dir, &name, is_dir);
    let result = match mode {
        ClipMode::Copy => copy_path_recursive(source, &destination, 0),
        ClipMode::Cut => match std::fs::rename(source, &destination) {
            Ok(()) => Ok(()),
            // 不同磁碟無法直接搬移：先複製，成功後再把原本的移到資源回收桶
            Err(_) => copy_path_recursive(source, &destination, 0)
                .and_then(|()| move_to_recycle_bin(source)),
        },
    };
    match result {
        Ok(()) => Ok(Some(destination)),
        Err(error) => {
            // 清掉做到一半的結果，避免留下不完整的檔案
            if std::fs::symlink_metadata(&destination).is_ok() {
                let _ = if destination.is_dir() {
                    std::fs::remove_dir_all(&destination)
                } else {
                    std::fs::remove_file(&destination)
                };
            }
            Err(error)
        }
    }
}

/// 剪下／複製時放進系統剪貼簿的文字：每行一個路徑（貼上時用來確認剪貼簿沒有被換掉）
fn clipboard_text(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.to_string_lossy())
        .collect::<Vec<_>>()
        .join("\n")
}

/// 刪除確認視窗裡，多個項目時最多列出幾個檔名
const DELETE_PREVIEW_NAMES: usize = 5;

/// 提示訊息裡的項目名稱：一個項目時是檔名，多個時是「N 個項目」（顯示時再翻譯）
fn items_name(paths: &[PathBuf]) -> String {
    match paths {
        [one] => one
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| one.display().to_string()),
        _ => items_count_message(paths.len()),
    }
}

/// 「N 個項目」的繁體中文原文；畫面上由 `localize_message` 轉成目前的語言
fn items_count_message(n: usize) -> String {
    format!("{n} 個項目")
}

/// 「N 個項目」：依介面語言
fn item_count_text(language: Language, n: usize) -> String {
    match language {
        Language::TraditionalChinese => format!("{n} 個項目"),
        Language::SimplifiedChinese => format!("{n} 个项目"),
        Language::English if n == 1 => "1 item".to_string(),
        Language::English => format!("{n} items"),
        Language::Japanese => format!("{n} 個の項目"),
    }
}

/// 預覽模式的右鍵選單：開啟、刪除、剪下、複製、貼上
/// 單選鈕，選中的圓點畫成藍色。egui 的圓點與文字共用同一個顏色設定，
/// 無法只改圓點，所以照常畫好之後在同一個位置蓋上藍色圓點，版面與操作完全不變。
fn blue_radio_value<V: PartialEq + Clone>(
    ui: &mut egui::Ui,
    current: &mut V,
    alternative: V,
    text: impl Into<egui::WidgetText>,
) -> egui::Response {
    let response = ui.radio_value(current, alternative.clone(), text);
    if *current == alternative && ui.is_rect_visible(response.rect) {
        let (small_icon_rect, _) = ui.spacing().icon_rectangles(response.rect);
        // 深色主題用較亮的藍，淺色主題用較深的藍，兩種背景上都看得清楚
        let blue = if ui.visuals().dark_mode {
            egui::Color32::from_rgb(90, 160, 255)
        } else {
            egui::Color32::from_rgb(30, 110, 230)
        };
        // 半徑比原本的圓點大一點點，蓋住反鋸齒邊緣的灰色
        ui.painter().circle_filled(
            small_icon_rect.center(),
            small_icon_rect.width() / 3.0 + 0.5,
            blue,
        );
    }
    response
}

/// `favorite`：（目標裡有沒有還不在我的最愛的，有沒有已經在我的最愛的）
fn file_context_menu(
    ui: &mut egui::Ui,
    language: Language,
    can_paste: bool,
    path: &Path,
    targets: &[PathBuf],
    favorite: (bool, bool),
    actions: &mut Vec<UiAction>,
) {
    // 選單文字不要換行：選單寬度跟著最長的項目走（英文、日文的文字比中文長）
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
    ui.set_min_width(96.0);
    if ui.button(tr(language, "開啟")).clicked() {
        actions.push(UiAction::Open(path.to_path_buf()));
        ui.close_menu();
    }
    ui.separator();
    // 多選時兩個都可能出現（有些已加入、有些還沒）
    if favorite.0 && ui.button(tr(language, "加入我的最愛")).clicked() {
        actions.push(UiAction::AddFavorites(targets.to_vec()));
        ui.close_menu();
    }
    if favorite.1 && ui.button(tr(language, "從我的最愛移除")).clicked() {
        actions.push(UiAction::RemoveFavorites(targets.to_vec()));
        ui.close_menu();
    }
    ui.separator();

    if ui.button(tr(language, "刪除")).clicked() {
        actions.push(UiAction::Delete(targets.to_vec()));
        ui.close_menu();
    }
    ui.separator();
    if ui.button(tr(language, "剪下")).clicked() {
        actions.push(UiAction::Cut(targets.to_vec()));
        ui.close_menu();
    }
    if ui.button(tr(language, "複製")).clicked() {
        actions.push(UiAction::Copy(targets.to_vec()));
        ui.close_menu();
    }
    if ui
        .add_enabled(can_paste, egui::Button::new(tr(language, "貼上")))
        .clicked()
    {
        actions.push(UiAction::Paste);
        ui.close_menu();
    }
}

/// 框選範圍 `band`（相對於縮圖區左上角）碰到哪些縮圖。只算到的那幾列，不用逐一檢查所有項目。
fn thumbs_in_band(
    band: egui::Rect,
    cell_w: f32,
    cell_h: f32,
    cols: usize,
    count: usize,
) -> BTreeSet<usize> {
    let mut covered = BTreeSet::new();
    if band.width() <= 0.0 && band.height() <= 0.0 || cols == 0 || count == 0 {
        return covered;
    }
    let first_row = (band.top() / cell_h).floor().max(0.0) as usize;
    let last_row = (band.bottom() / cell_h).floor().max(0.0) as usize;
    let first_col = (band.left() / cell_w).floor().max(0.0) as usize;
    let last_col = ((band.right() / cell_w).floor().max(0.0) as usize).min(cols - 1);
    if first_col >= cols {
        return covered;
    }
    for row in first_row..=last_row {
        for col in first_col..=last_col {
            let index = row * cols + col;
            if index >= count {
                return covered;
            }
            covered.insert(index);
        }
    }
    covered
}

/// 預覽模式空白處的右鍵選單：只有「貼上」
fn empty_area_context_menu(
    ui: &mut egui::Ui,
    language: Language,
    can_paste: bool,
    actions: &mut Vec<UiAction>,
) {
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
    ui.set_min_width(96.0);
    if ui
        .add_enabled(can_paste, egui::Button::new(tr(language, "貼上")))
        .clicked()
    {
        actions.push(UiAction::Paste);
        ui.close_menu();
    }
}

fn tree_roots_fast() -> Vec<TreeNode> {
    let mut v = Vec::new();
    if let Some(h) = home_dir() {
        v.push(TreeNode::new("使用者資料夾".to_string(), h));
    }
    let known: [(&str, &[&str]); 6] = [
        ("桌面", &["Desktop", "桌面"]),
        ("下載", &["Downloads", "下載"]),
        ("文件", &["Documents", "文件"]),
        ("圖片", &["Pictures", "圖片"]),
        ("影片", &["Videos", "影片"]),
        ("音樂", &["Music", "音樂"]),
    ];
    for (label, names) in known {
        if let Some(p) = known_folder(names) {
            v.push(TreeNode::new(label.to_string(), p));
        }
    }
    v
}

/// 磁碟機清單。Windows 要逐一檢查 C: 到 Z:，斷線的網路磁碟或休眠中的外接硬碟可能讓
/// 每一個磁碟卡好幾秒，所以這個函式只能在背景執行緒呼叫。
fn tree_drive_roots() -> Vec<TreeNode> {
    let mut v = Vec::new();
    #[cfg(windows)]
    {
        for letter in b'C'..=b'Z' {
            let p = PathBuf::from(format!("{}:\\", letter as char));
            if p.exists() {
                v.push(TreeNode::new(format!("本機磁碟 ({}:)", letter as char), p));
            }
        }
    }
    #[cfg(not(windows))]
    {
        v.push(TreeNode::new("/".to_string(), PathBuf::from("/")));
    }
    v
}

fn spawn_drive_probe() -> Option<Receiver<Vec<TreeNode>>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("drive-probe".to_string())
        .spawn(move || {
            let _ = tx.send(tree_drive_roots());
        })
        .ok()?;
    Some(rx)
}

fn clear_tree_expansion_state(ctx: &egui::Context, nodes: &[TreeNode]) {
    for node in nodes {
        let id = egui::Id::new(("filesystem_tree", node.path.clone()));
        if let Some(state) = egui::collapsing_header::CollapsingState::load(ctx, id) {
            state.remove(ctx);
        }
        if let Some(children) = &node.children {
            clear_tree_expansion_state(ctx, children);
        }
    }
}

/// 樹狀資料夾一次繪製用到的共用狀態與輸出
struct TreeCtx<'a> {
    /// 目前位置（以藍字標示）
    current: Option<&'a Path>,
    language: Language,
    expanded_paths: &'a mut HashSet<String>,
    expansion_changed: bool,
    clicked: Option<PathBuf>,
    /// 右鍵選單按了「全部收合」
    collapse_all: bool,
    /// 「跟隨目前位置」已經展開並捲動到目標，或確定到不了
    reveal_done: bool,
    favorites: &'a [PathBuf],
    /// 右鍵選單按了加入（true）或移除（false）我的最愛
    favorite_toggle: Option<(PathBuf, bool)>,
}

/// 路徑比較用的元件清單。Windows 路徑不分大小寫，開檔對話框給的磁碟代號大小寫也可能不同。
fn path_compare_parts(path: &Path) -> Vec<String> {
    path.components()
        .filter(|c| !matches!(c, std::path::Component::CurDir))
        .map(|c| {
            let s = c.as_os_str().to_string_lossy();
            if cfg!(windows) {
                s.to_lowercase()
            } else {
                s.into_owned()
            }
        })
        .collect()
}

/// 兩個路徑是不是同一個（Windows 不分大小寫）
fn same_path(a: &Path, b: &Path) -> bool {
    path_compare_parts(a) == path_compare_parts(b)
}

/// 依路徑判斷項目種類（我的最愛面板的圖示用）；`None` 表示找不到這個項目
fn path_entry_kind(path: &Path) -> Option<EntryKind> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.is_dir() {
        return Some(EntryKind::Folder);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    Some(if VIDEO_EXTS.contains(&ext.as_str()) {
        EntryKind::Video
    } else if ext == "pdf" {
        EntryKind::Pdf
    } else if document::DOCUMENT_EXTS.contains(&ext.as_str()) {
        // 要在壓縮檔之前判斷：DOCX 與 ODT 的檔頭就是 ZIP
        EntryKind::Document
    } else if ARCHIVE_EXTS.contains(&ext.as_str()) || detect_archive(path).is_some() {
        EntryKind::Archive
    } else {
        EntryKind::Image
    })
}

/// `ancestor` 是 `path` 本身或它的上層資料夾
fn path_is_within(path: &Path, ancestor: &Path) -> bool {
    let p = path_compare_parts(path);
    let a = path_compare_parts(ancestor);
    !a.is_empty() && p.len() >= a.len() && p[..a.len()] == a[..]
}

/// 在多個樹根中挑出包含 `target` 的最深那一個（例如「下載」優先於「C:」），
/// 這樣展開的層數最少。
fn pick_reveal_root(roots: &[TreeNode], target: &Path) -> Option<usize> {
    roots
        .iter()
        .enumerate()
        .filter(|(_, r)| path_is_within(target, &r.path))
        .max_by_key(|(_, r)| path_compare_parts(&r.path).len())
        .map(|(i, _)| i)
}

/// `reveal` 有值時，表示這個節點在「跟隨目前位置」的路徑上：上層一律展開，
/// 目標本身捲動到可見範圍中央。展開後不會自動收合，和 Windows 檔案總管相同，
/// 避免把使用者自己展開的分支一起收掉。
fn tree_ui(ui: &mut egui::Ui, node: &mut TreeNode, reveal: Option<&Path>, tc: &mut TreeCtx) {
    let language = tc.language;
    let is_cur = tc
        .current
        .is_some_and(|c| path_compare_parts(c) == path_compare_parts(&node.path));
    let is_reveal_target =
        reveal.is_some_and(|t| path_compare_parts(t) == path_compare_parts(&node.path));
    let id_path = node.path.clone();
    let tree_state_id = egui::Id::new(("filesystem_tree", node.path.clone()));
    let path_key = node.path.to_string_lossy().into_owned();
    let default_open = tc.expanded_paths.contains(&path_key);
    let response = ui
        .push_id(id_path, |ui| {
            let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
                ui.ctx(),
                tree_state_id,
                default_open,
            );
            if reveal.is_some() && !is_reveal_target {
                state.set_open(true);
            }
            let header = state.show_header(ui, |ui| {
                let icon_response = paint_tree_icon(ui, node);
                let display_name = match node.name.as_str() {
                    "使用者資料夾" | "桌面" | "下載" | "文件" | "圖片" | "影片" | "音樂" => {
                        tr(
                            language,
                            match node.name.as_str() {
                                "使用者資料夾" => "使用者資料夾",
                                "桌面" => "桌面",
                                "下載" => "下載",
                                "文件" => "文件",
                                "圖片" => "圖片",
                                "影片" => "影片",
                                _ => "音樂",
                            },
                        )
                        .to_string()
                    }
                    _ if node.name.starts_with("本機磁碟 (") => match language {
                        Language::TraditionalChinese => node.name.clone(),
                        Language::SimplifiedChinese => node.name.replace("本機磁碟", "本地磁盘"),
                        Language::English => node.name.replace("本機磁碟", "Local Disk"),
                        Language::Japanese => node.name.replace("本機磁碟", "ローカルディスク"),
                    },
                    _ => node.name.clone(),
                };
                let label_text = if is_cur {
                    egui::RichText::new(display_name)
                        .strong()
                        .color(egui::Color32::from_rgb(120, 170, 255))
                } else {
                    egui::RichText::new(display_name)
                };
                let label = ui
                    .add(egui::Label::new(label_text).sense(egui::Sense::click()))
                    .on_hover_cursor(egui::CursorIcon::Default);
                if icon_response.clicked() || label.clicked() {
                    tc.clicked = Some(node.path.clone());
                }
                label.context_menu(|ui| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    let is_favorite = tc.favorites.iter().any(|f| same_path(f, &node.path));
                    let text = if is_favorite {
                        "從我的最愛移除"
                    } else {
                        "加入我的最愛"
                    };
                    if ui.button(tr(language, text)).clicked() {
                        tc.favorite_toggle = Some((node.path.clone(), !is_favorite));
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button(tr(language, "全部收合")).clicked() {
                        tc.collapse_all = true;
                        ui.close_menu();
                    }
                });
            });
            let is_open = header.is_open();
            let response = header.body(|ui| {
                node.ensure_children(ui.ctx());
                if node.loading.is_some() {
                    ui.spinner();
                }
                if let Some(children) = node.children.as_mut() {
                    let mut next_found = false;
                    for child in children {
                        let child_reveal =
                            reveal.filter(|t| !is_reveal_target && path_is_within(t, &child.path));
                        next_found |= child_reveal.is_some();
                        tree_ui(ui, child, child_reveal, tc);
                    }
                    // 子資料夾已讀完卻找不到下一層（隱藏資料夾、權限不足、已被刪除）：放棄跟隨
                    if reveal.is_some() && !is_reveal_target && !next_found {
                        tc.reveal_done = true;
                    }
                }
            });
            if is_open {
                if tc.expanded_paths.insert(path_key.clone()) {
                    tc.expansion_changed = true;
                }
            } else if tc.expanded_paths.remove(&path_key) {
                tc.expansion_changed = true;
            }
            response
        })
        .inner;
    if is_reveal_target {
        ui.scroll_to_rect(response.1.response.rect, Some(egui::Align::Center));
        tc.reveal_done = true;
    }
    if response.1.response.clicked() {
        tc.clicked = Some(node.path.clone());
    }
}

fn paint_tree_icon(ui: &mut egui::Ui, node: &TreeNode) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(18.0, 16.0), egui::Sense::click());
    let painter = ui.painter();
    let is_drive = node.name.starts_with("本機磁碟") || node.path.to_string_lossy().ends_with(':');
    if is_drive {
        let body = egui::Rect::from_min_max(
            rect.min + egui::vec2(1.0, 3.0),
            rect.max - egui::vec2(1.0, 1.0),
        );
        painter.rect_filled(body, 2.0, egui::Color32::from_rgb(166, 177, 185));
        painter.rect_filled(
            egui::Rect::from_min_max(
                body.min + egui::vec2(2.0, 2.0),
                egui::pos2(body.right() - 2.0, body.center().y),
            ),
            1.0,
            egui::Color32::from_rgb(224, 231, 235),
        );
        painter.circle_filled(
            egui::pos2(body.right() - 3.0, body.bottom() - 2.0),
            1.0,
            egui::Color32::from_rgb(70, 145, 210),
        );
    } else {
        let back = egui::Rect::from_min_max(
            rect.min + egui::vec2(1.0, 3.0),
            rect.max - egui::vec2(1.0, 1.0),
        );
        let tab = egui::Rect::from_min_max(
            rect.min + egui::vec2(2.0, 1.0),
            rect.min + egui::vec2(9.0, 6.0),
        );
        let color = match node.name.as_str() {
            "桌面" => egui::Color32::from_rgb(91, 173, 226),
            "下載" => egui::Color32::from_rgb(86, 183, 133),
            "文件" => egui::Color32::from_rgb(157, 174, 192),
            "圖片" => egui::Color32::from_rgb(83, 166, 213),
            "影片" => egui::Color32::from_rgb(156, 125, 207),
            "音樂" => egui::Color32::from_rgb(220, 133, 145),
            _ => egui::Color32::from_rgb(237, 190, 83),
        };
        painter.rect_filled(back, 2.0, color.gamma_multiply(0.88));
        painter.rect_filled(tab, 1.5, color);
        let front = egui::Rect::from_min_max(
            rect.min + egui::vec2(1.0, 6.0),
            rect.max - egui::vec2(1.0, 1.0),
        );
        painter.rect_filled(front, 2.0, color);
        painter.line_segment(
            [
                front.left_bottom() + egui::vec2(1.0, -1.0),
                front.right_bottom() + egui::vec2(-1.0, -1.0),
            ],
            egui::Stroke::new(1.0_f32, color.gamma_multiply(0.75)),
        );
    }
    response
}
// ───────────────────────── 記住閱讀進度 ─────────────────────────

#[derive(Clone, Copy, PartialEq, Default)]
enum Language {
    #[default]
    TraditionalChinese,
    SimplifiedChinese,
    English,
    Japanese,
}

impl Language {
    fn from_code(code: &str) -> Self {
        match code {
            "zh-CN" => Self::SimplifiedChinese,
            "en" => Self::English,
            "ja" => Self::Japanese,
            _ => Self::TraditionalChinese,
        }
    }

    fn code(self) -> &'static str {
        match self {
            Self::TraditionalChinese => "zh-TW",
            Self::SimplifiedChinese => "zh-CN",
            Self::English => "en",
            Self::Japanese => "ja",
        }
    }

    fn language_names(self) -> [&'static str; 4] {
        match self {
            Self::TraditionalChinese => ["繁體中文", "简体中文", "English", "日本語"],
            Self::SimplifiedChinese => ["繁体中文", "简体中文", "English", "日本語"],
            Self::English => [
                "Traditional Chinese",
                "Simplified Chinese",
                "English",
                "Japanese",
            ],
            Self::Japanese => ["繁体字中国語", "簡体字中国語", "英語", "日本語"],
        }
    }

    fn about_text(
        self,
        version: &str,
        cache: String,
        thumb_count: usize,
        thumb_bytes: String,
        cache_location: String,
    ) -> (&'static str, String) {
        let body = match self {
            Self::TraditionalChinese => format!("版本：{version}\n快取用量：約 {cache}\n縮圖暫存檔：{thumb_count} 個，{thumb_bytes}\n縮圖暫存檔位置：{cache_location}\n程式語言：Rust\n需求提供者：R-Yong\n本程式由生成式 AI 協助製作。"),
            Self::SimplifiedChinese => format!("版本：{version}\n缓存用量：约 {cache}\n缩略图缓存文件：{thumb_count} 个，{thumb_bytes}\n缩略图缓存文件位置：{cache_location}\n编程语言：Rust\n需求提供者：R-Yong\n本程序由生成式 AI 协助制作。"),
            Self::English => format!("Version: {version}\nCache usage: approx. {cache}\nThumbnail cache files: {thumb_count}, {thumb_bytes}\nThumbnail cache location: {cache_location}\nProgramming language: Rust\nRequirements provided by: R-Yong\nThis application was made with generative AI assistance."),
            Self::Japanese => format!("バージョン：{version}\nキャッシュ使用量：約 {cache}\nサムネイルキャッシュ：{thumb_count} 個、{thumb_bytes}\nサムネイル一時ファイルの場所：{cache_location}\nプログラミング言語：Rust\n要件提供者：R-Yong\n本アプリは生成 AI の支援を受けて作成されました。"),
        };
        let title = match self {
            Self::TraditionalChinese => "關於 RY MangaReader",
            Self::SimplifiedChinese => "关于 RY MangaReader",
            Self::English => "About RY MangaReader",
            Self::Japanese => "RY MangaReader について",
        };
        (title, body)
    }
}

fn tr(language: Language, traditional: &'static str) -> &'static str {
    match (language, traditional) {
        (Language::SimplifiedChinese, "檔案") => "文件",
        (Language::English, "檔案") => "File",
        (Language::Japanese, "檔案") => "ファイル",
        (Language::SimplifiedChinese, "檢視") => "视图",
        (Language::English, "檢視") => "View",
        (Language::Japanese, "檢視") => "表示",
        (Language::SimplifiedChinese, "我的最愛") => "收藏夹",
        (Language::English, "我的最愛") => "Favorites",
        (Language::Japanese, "我的最愛") => "お気に入り",
        (Language::SimplifiedChinese, "加入我的最愛") => "加入收藏夹",
        (Language::English, "加入我的最愛") => "Add to Favorites",
        (Language::Japanese, "加入我的最愛") => "お気に入りに追加",
        (Language::SimplifiedChinese, "從我的最愛移除") => "从收藏夹移除",
        (Language::English, "從我的最愛移除") => "Remove from Favorites",
        (Language::Japanese, "從我的最愛移除") => "お気に入りから削除",
        (Language::SimplifiedChinese, "開啟所在資料夾") => "打开所在文件夹",
        (Language::English, "開啟所在資料夾") => "Open Containing Folder",
        (Language::Japanese, "開啟所在資料夾") => "保存先のフォルダーを開く",
        (Language::SimplifiedChinese, "找不到這個項目") => "找不到这个项目",
        (Language::English, "找不到這個項目") => "This item can't be found",
        (Language::Japanese, "找不到這個項目") => "この項目が見つかりません",
        (Language::SimplifiedChinese, "在檔案或資料夾上按右鍵即可加入") => {
            "在文件或文件夹上右击即可加入"
        }
        (Language::English, "在檔案或資料夾上按右鍵即可加入") => {
            "Right-click a file or folder to add it"
        }
        (Language::Japanese, "在檔案或資料夾上按右鍵即可加入") => {
            "ファイルやフォルダーを右クリックして追加"
        }
        (Language::SimplifiedChinese, "圖片資訊") => "图片信息",
        (Language::English, "圖片資訊") => "Image Info",
        (Language::Japanese, "圖片資訊") => "画像情報",
        (Language::SimplifiedChinese, "位置") => "位置",
        (Language::English, "位置") => "Location",
        (Language::Japanese, "位置") => "場所",
        (Language::SimplifiedChinese, "頁碼") => "页码",
        (Language::English, "頁碼") => "Page",
        (Language::Japanese, "頁碼") => "ページ",
        (Language::SimplifiedChinese, "格式") => "格式",
        (Language::English, "格式") => "Format",
        (Language::Japanese, "格式") => "形式",
        (Language::SimplifiedChinese, "原始尺寸") => "原始尺寸",
        (Language::English, "原始尺寸") => "Original size",
        (Language::Japanese, "原始尺寸") => "元のサイズ",
        (Language::SimplifiedChinese, "顯示尺寸") => "显示尺寸",
        (Language::English, "顯示尺寸") => "Displayed size",
        (Language::Japanese, "顯示尺寸") => "表示サイズ",
        (Language::SimplifiedChinese, "檔案大小") => "文件大小",
        (Language::English, "檔案大小") => "File size",
        (Language::Japanese, "檔案大小") => "ファイルサイズ",
        (Language::SimplifiedChinese, "畫格數") => "帧数",
        (Language::English, "畫格數") => "Frames",
        (Language::Japanese, "畫格數") => "フレーム数",
        (Language::SimplifiedChinese, "影片長度") => "视频时长",
        (Language::English, "影片長度") => "Duration",
        (Language::Japanese, "影片長度") => "再生時間",
        (Language::SimplifiedChinese, "修改日期") => "修改日期",
        (Language::English, "修改日期") => "Modified",
        (Language::Japanese, "修改日期") => "更新日時",
        (Language::SimplifiedChinese, "沒有選取的項目") => "没有选中的项目",
        (Language::English, "沒有選取的項目") => "Nothing selected",
        (Language::Japanese, "沒有選取的項目") => "選択された項目がありません",
        (Language::SimplifiedChinese, "明度") => "明度",

        (Language::English, "明度") => "Tone",
        (Language::Japanese, "明度") => "明度",
        (Language::SimplifiedChinese, "啟用明度調整") => "启用明度调整",
        (Language::English, "啟用明度調整") => "Enable Tone Adjustment",
        (Language::Japanese, "啟用明度調整") => "明度調整を有効にする",
        (Language::SimplifiedChinese, "亮度") => "亮度",
        (Language::English, "亮度") => "Brightness",
        (Language::Japanese, "亮度") => "明るさ",
        (Language::SimplifiedChinese, "對比") => "对比度",
        (Language::English, "對比") => "Contrast",
        (Language::Japanese, "對比") => "コントラスト",
        (Language::SimplifiedChinese, "自動色階") => "自动色阶",
        (Language::English, "自動色階") => "Auto Levels",
        (Language::Japanese, "自動色階") => "自動レベル補正",
        (Language::SimplifiedChinese, "全部收合") => "全部折叠",

        (Language::English, "全部收合") => "Collapse All",
        (Language::Japanese, "全部收合") => "すべて折りたたむ",
        (Language::SimplifiedChinese, "樹狀資料夾跟隨目前位置") => {
            "文件夹树跟随当前位置"
        }
        (Language::English, "樹狀資料夾跟隨目前位置") => "Folder Tree Follows Location",
        (Language::Japanese, "樹狀資料夾跟隨目前位置") => {
            "フォルダーツリーを現在地に追従"
        }
        (Language::SimplifiedChinese, "放大鏡設定…") => "放大镜设置…",

        (Language::English, "放大鏡設定…") => "Magnifier Settings…",
        (Language::Japanese, "放大鏡設定…") => "ルーペ設定…",
        (Language::SimplifiedChinese, "放大鏡設定") => "放大镜设置",
        (Language::English, "放大鏡設定") => "Magnifier Settings",
        (Language::Japanese, "放大鏡設定") => "ルーペ設定",
        (Language::SimplifiedChinese, "放大倍率") => "放大倍率",
        (Language::English, "放大倍率") => "Zoom",
        (Language::Japanese, "放大倍率") => "倍率",
        (Language::SimplifiedChinese, "放大鏡大小") => "放大镜大小",
        (Language::English, "放大鏡大小") => "Size",
        (Language::Japanese, "放大鏡大小") => "サイズ",
        (Language::SimplifiedChinese, "閱讀時按滑鼠中鍵或工具列的 🔍 開關放大鏡") => {
            "阅读时按鼠标中键或工具栏的 🔍 开关放大镜"
        }
        (Language::English, "閱讀時按滑鼠中鍵或工具列的 🔍 開關放大鏡") => {
            "While reading, press the middle mouse button or 🔍 to toggle it"
        }
        (Language::Japanese, "閱讀時按滑鼠中鍵或工具列的 🔍 開關放大鏡") => {
            "閲覧中に中ボタンまたは 🔍 でオン／オフ"
        }
        (Language::SimplifiedChinese, "自動播放") => "自动播放",

        (Language::English, "自動播放") => "Slideshow",
        (Language::Japanese, "自動播放") => "自動再生",
        (Language::SimplifiedChinese, "排序") => "排序",
        (Language::English, "排序") => "Sort",
        (Language::Japanese, "排序") => "並べ替え",
        (Language::SimplifiedChinese, "語言") => "语言",
        (Language::English, "語言") => "Language",
        (Language::Japanese, "語言") => "言語",
        (Language::SimplifiedChinese, "說明") => "帮助",
        (Language::English, "說明") => "Help",
        (Language::Japanese, "說明") => "ヘルプ",
        (Language::SimplifiedChinese, "關於 RY MangaReader") => "关于 RY MangaReader",
        (Language::English, "關於 RY MangaReader") => "About RY MangaReader",
        (Language::Japanese, "關於 RY MangaReader") => "RY MangaReader について",
        (Language::SimplifiedChinese, "開啟檔案…  (Ctrl+O)") => "打开文件…  (Ctrl+O)",
        (Language::English, "開啟檔案…  (Ctrl+O)") => "Open File…  (Ctrl+O)",
        (Language::Japanese, "開啟檔案…  (Ctrl+O)") => "ファイルを開く…  (Ctrl+O)",
        (Language::SimplifiedChinese, "刪除縮圖暫存檔") => "删除缩略图缓存",
        (Language::English, "刪除縮圖暫存檔") => "Clear Thumbnail Cache",
        (Language::Japanese, "刪除縮圖暫存檔") => "サムネイルキャッシュを削除",
        (Language::SimplifiedChinese, "已清除縮圖暫存檔") => "已清除缩略图缓存",
        (Language::English, "已清除縮圖暫存檔") => "Thumbnail cache cleared",
        (Language::Japanese, "已清除縮圖暫存檔") => "サムネイルキャッシュを削除しました",
        (Language::SimplifiedChinese, "清除縮圖暫存檔失敗") => "清除缩略图缓存失败",
        (Language::English, "清除縮圖暫存檔失敗") => "Failed to clear thumbnail cache",
        (Language::Japanese, "清除縮圖暫存檔失敗") => {
            "サムネイルキャッシュを削除できませんでした"
        }
        (Language::SimplifiedChinese, "開啟資料夾…") => "打开文件夹…",
        (Language::English, "開啟資料夾…") => "Open Folder…",
        (Language::Japanese, "開啟資料夾…") => "フォルダーを開く…",
        (Language::SimplifiedChinese, "重新整理  (F5)") => "刷新  (F5)",
        (Language::English, "重新整理  (F5)") => "Refresh  (F5)",
        (Language::Japanese, "重新整理  (F5)") => "更新  (F5)",
        (Language::SimplifiedChinese, "清除閱覽紀錄與上次位置") => {
            "清除阅读记录和上次位置"
        }
        (Language::English, "清除閱覽紀錄與上次位置") => {
            "Clear Reading History and Last Location"
        }
        (Language::Japanese, "清除閱覽紀錄與上次位置") => "閲覧履歴と前回の場所を消去",
        (Language::SimplifiedChinese, "關閉並回到縮圖  (Esc)") => "关闭并返回缩略图  (Esc)",
        (Language::English, "關閉並回到縮圖  (Esc)") => {
            "Close and Return to Thumbnails  (Esc)"
        }
        (Language::Japanese, "關閉並回到縮圖  (Esc)") => "閉じてサムネイルに戻る  (Esc)",
        (Language::SimplifiedChinese, "離開") => "退出",
        (Language::English, "離開") => "Exit",
        (Language::Japanese, "離開") => "終了",
        (Language::SimplifiedChinese, "播放") => "播放",
        (Language::English, "播放") => "Play",
        (Language::Japanese, "播放") => "再生",
        (Language::SimplifiedChinese, "逆向播放") => "反向播放",
        (Language::English, "逆向播放") => "Play in Reverse",
        (Language::Japanese, "逆向播放") => "逆方向に再生",
        (Language::SimplifiedChinese, "停止") => "停止",
        (Language::English, "停止") => "Stop",
        (Language::Japanese, "停止") => "停止",
        (Language::SimplifiedChinese, "播放設定…") => "播放设置…",
        (Language::English, "播放設定…") => "Slideshow Settings…",
        (Language::Japanese, "播放設定…") => "再生設定…",
        (Language::SimplifiedChinese, "顯示側邊欄") => "显示侧边栏",
        (Language::English, "顯示側邊欄") => "Show Sidebar",
        (Language::Japanese, "顯示側邊欄") => "サイドバーを表示",
        (Language::SimplifiedChinese, "雙頁並排  (S)") => "双页并排  (S)",
        (Language::English, "雙頁並排  (S)") => "Two-page Spread  (S)",
        (Language::Japanese, "雙頁並排  (S)") => "見開き表示  (S)",
        (Language::SimplifiedChinese, "封面單獨顯示  (C)") => "封面单独显示  (C)",
        (Language::English, "封面單獨顯示  (C)") => "Show Cover Alone  (C)",
        (Language::Japanese, "封面單獨顯示  (C)") => "表紙を単独表示  (C)",
        (Language::SimplifiedChinese, "雙頁由右至左排列  (R)") => "双页从右向左排列  (R)",
        (Language::English, "雙頁由右至左排列  (R)") => "Right-to-left Spread  (R)",
        (Language::Japanese, "雙頁由右至左排列  (R)") => "見開きを右から左に配置  (R)",
        (Language::SimplifiedChinese, "調整介面大小") => "调整界面大小",
        (Language::English, "調整介面大小") => "Interface Size",
        (Language::Japanese, "調整介面大小") => "画面表示のサイズ",
        (Language::SimplifiedChinese, "縮小") => "缩小",
        (Language::English, "縮小") => "Smaller",
        (Language::Japanese, "縮小") => "縮小",
        (Language::SimplifiedChinese, "放大") => "放大",
        (Language::English, "放大") => "Larger",
        (Language::Japanese, "放大") => "拡大",
        (Language::SimplifiedChinese, "重設") => "重置",
        (Language::English, "重設") => "Reset",
        (Language::Japanese, "重設") => "リセット",
        (Language::SimplifiedChinese, "全螢幕  (F11)") => "全屏  (F11)",
        (Language::English, "全螢幕  (F11)") => "Fullscreen  (F11)",
        (Language::Japanese, "全螢幕  (F11)") => "全画面表示  (F11)",
        (Language::SimplifiedChinese, "符合視窗  (1)") => "适合窗口  (1)",
        (Language::English, "符合視窗  (1)") => "Fit to Window  (1)",
        (Language::Japanese, "符合視窗  (1)") => "ウィンドウに合わせる  (1)",
        (Language::SimplifiedChinese, "符合寬度  (2)") => "适合宽度  (2)",
        (Language::English, "符合寬度  (2)") => "Fit Width  (2)",
        (Language::Japanese, "符合寬度  (2)") => "幅に合わせる  (2)",
        (Language::SimplifiedChinese, "原始大小  (3)") => "原始大小  (3)",
        (Language::English, "原始大小  (3)") => "Original Size  (3)",
        (Language::Japanese, "原始大小  (3)") => "原寸大  (3)",
        (Language::SimplifiedChinese, "依檔名") => "按文件名",
        (Language::English, "依檔名") => "By Name",
        (Language::Japanese, "依檔名") => "名前順",
        (Language::SimplifiedChinese, "依類型") => "按类型",
        (Language::English, "依類型") => "By Type",
        (Language::Japanese, "依類型") => "種類順",
        (Language::SimplifiedChinese, "依修改日期") => "按修改日期",
        (Language::English, "依修改日期") => "By Modified Date",
        (Language::Japanese, "依修改日期") => "更新日時順",
        (Language::SimplifiedChinese, "依檔案大小") => "按文件大小",
        (Language::English, "依檔案大小") => "By File Size",
        (Language::Japanese, "依檔案大小") => "ファイルサイズ順",
        (Language::SimplifiedChinese, "遞增") => "升序",
        (Language::English, "遞增") => "Ascending",
        (Language::Japanese, "遞增") => "昇順",
        (Language::SimplifiedChinese, "遞減") => "降序",
        (Language::English, "遞減") => "Descending",
        (Language::Japanese, "遞減") => "降順",
        (Language::SimplifiedChinese, "自動播放設定") => "自动播放设置",
        (Language::English, "自動播放設定") => "Slideshow Settings",
        (Language::Japanese, "自動播放設定") => "自動再生設定",
        (Language::SimplifiedChinese, "每張圖片切換間隔（秒）") => {
            "每张图片切换间隔（秒）"
        }
        (Language::English, "每張圖片切換間隔（秒）") => "Interval per image (seconds)",
        (Language::Japanese, "每張圖片切換間隔（秒）") => "画像の切り替え間隔（秒）",
        (Language::SimplifiedChinese, "套用") => "应用",
        (Language::English, "套用") => "Apply",
        (Language::Japanese, "套用") => "適用",
        (Language::SimplifiedChinese, "取消") => "取消",
        (Language::English, "取消") => "Cancel",
        (Language::Japanese, "取消") => "キャンセル",
        (Language::SimplifiedChinese, "樹狀資料夾") => "文件夹树",
        (Language::English, "樹狀資料夾") => "Folder Tree",
        (Language::Japanese, "樹狀資料夾") => "フォルダーツリー",
        (Language::SimplifiedChinese, "載入中…") => "正在加载…",
        (Language::English, "載入中…") => "Loading…",
        (Language::Japanese, "載入中…") => "読み込み中…",
        (Language::SimplifiedChinese, "縮圖大小") => "缩略图大小",
        (Language::English, "縮圖大小") => "Thumbnail Size",
        (Language::Japanese, "縮圖大小") => "サムネイルサイズ",
        (Language::SimplifiedChinese, "這個資料夾裡沒有支援的檔案") => {
            "此文件夹中没有受支持的文件"
        }
        (Language::English, "這個資料夾裡沒有支援的檔案") => {
            "No supported files in this folder"
        }
        (Language::Japanese, "這個資料夾裡沒有支援的檔案") => {
            "このフォルダーに対応するファイルはありません"
        }
        (Language::SimplifiedChinese, "正在讀取資料夾…") => "正在读取文件夹…",
        (Language::English, "正在讀取資料夾…") => "Reading folder…",
        (Language::Japanese, "正在讀取資料夾…") => "フォルダーを読み込み中…",
        (Language::SimplifiedChinese, "搜尋檔案…") => "搜索文件…",
        (Language::English, "搜尋檔案…") => "Search files…",
        (Language::Japanese, "搜尋檔案…") => "ファイルを検索…",
        (Language::SimplifiedChinese, "壓縮檔內容（點選跳到該頁）") => {
            "压缩文件内容（点击跳到该页）"
        }
        (Language::English, "壓縮檔內容（點選跳到該頁）") => {
            "Archive contents (select to jump to page)"
        }
        (Language::Japanese, "壓縮檔內容（點選跳到該頁）") => {
            "圧縮ファイルの内容（クリックしてページへ移動）"
        }
        (Language::SimplifiedChinese, "上一個檔案 / 資料夾") => "上一个文件 / 文件夹",
        (Language::English, "上一個檔案 / 資料夾") => "Previous file / folder",
        (Language::Japanese, "上一個檔案 / 資料夾") => "前のファイル / フォルダー",
        (Language::SimplifiedChinese, "下一個檔案 / 資料夾") => "下一个文件 / 文件夹",
        (Language::English, "下一個檔案 / 資料夾") => "Next file / folder",
        (Language::Japanese, "下一個檔案 / 資料夾") => "次のファイル / フォルダー",
        (Language::SimplifiedChinese, "上一個資料夾") => "上一个文件夹",
        (Language::English, "上一個資料夾") => "Previous folder",
        (Language::Japanese, "上一個資料夾") => "前のフォルダー",
        (Language::SimplifiedChinese, "下一個資料夾") => "下一个文件夹",
        (Language::English, "下一個資料夾") => "Next folder",
        (Language::Japanese, "下一個資料夾") => "次のフォルダー",
        (Language::SimplifiedChinese, "已經是最後一個，沒有下一個資料夾了") => {
            "已经是最后一个，没有下一个文件夹了"
        }
        (Language::English, "已經是最後一個，沒有下一個資料夾了") => {
            "This is the last folder; there is no next folder"
        }
        (Language::Japanese, "已經是最後一個，沒有下一個資料夾了") => {
            "最後のフォルダーです。次のフォルダーはありません"
        }
        (Language::SimplifiedChinese, "已經是第一個，沒有上一個資料夾了") => {
            "已经是第一个，没有上一个文件夹了"
        }
        (Language::English, "已經是第一個，沒有上一個資料夾了") => {
            "This is the first folder; there is no previous folder"
        }
        (Language::Japanese, "已經是第一個，沒有上一個資料夾了") => {
            "最初のフォルダーです。前のフォルダーはありません"
        }
        (Language::SimplifiedChinese, "已略過無法讀取的壓縮檔項目") => {
            "已跳过无法读取的压缩文件项目"
        }
        (Language::English, "已略過無法讀取的壓縮檔項目") => {
            "Skipped unreadable archive entries"
        }
        (Language::Japanese, "已略過無法讀取的壓縮檔項目") => {
            "読み取れない圧縮ファイル内の項目をスキップしました"
        }
        (Language::SimplifiedChinese, "名稱") => "名称",
        (Language::English, "名稱") => "Name",
        (Language::Japanese, "名稱") => "名前",
        (Language::SimplifiedChinese, "類型") => "类型",
        (Language::English, "類型") => "Type",
        (Language::Japanese, "類型") => "種類",
        (Language::SimplifiedChinese, "日期") => "日期",
        (Language::English, "日期") => "Date",
        (Language::Japanese, "日期") => "日付",
        (Language::SimplifiedChinese, "關閉，回到縮圖") => "关闭，返回缩略图",
        (Language::English, "關閉，回到縮圖") => "Close and return to thumbnails",
        (Language::Japanese, "關閉，回到縮圖") => "閉じてサムネイルに戻る",
        (Language::SimplifiedChinese, "沒有可顯示的畫格") => "没有可显示的帧",
        (Language::English, "沒有可顯示的畫格") => "No displayable frames",
        (Language::Japanese, "沒有可顯示的畫格") => "表示可能なフレームがありません",
        (Language::SimplifiedChinese, "尚未開啟任何檔案") => "尚未打开任何文件",
        (Language::English, "尚未開啟任何檔案") => "No file is open",
        (Language::Japanese, "尚未開啟任何檔案") => "ファイルが開かれていません",
        (Language::SimplifiedChinese, "背景解碼執行緒已停止") => "后台解码线程已停止",
        (Language::English, "背景解碼執行緒已停止") => "Background decoder has stopped",
        (Language::Japanese, "背景解碼執行緒已停止") => {
            "バックグラウンドデコーダーが停止しました"
        }
        (Language::SimplifiedChinese, "已經是最後一個，沒有下一個檔案 / 資料夾了") => {
            "已经是最后一个，没有下一个文件/文件夹"
        }
        (Language::English, "已經是最後一個，沒有下一個檔案 / 資料夾了") => {
            "This is the last item; there is no next file or folder"
        }
        (Language::Japanese, "已經是最後一個，沒有下一個檔案 / 資料夾了") => {
            "最後の項目です。次のファイルまたはフォルダーはありません"
        }
        (Language::SimplifiedChinese, "已經是第一個，沒有上一個檔案 / 資料夾了") => {
            "已经是第一个，没有上一个文件/文件夹"
        }
        (Language::English, "已經是第一個，沒有上一個檔案 / 資料夾了") => {
            "This is the first item; there is no previous file or folder"
        }
        (Language::Japanese, "已經是第一個，沒有上一個檔案 / 資料夾了") => {
            "最初の項目です。前のファイルまたはフォルダーはありません"
        }
        (Language::SimplifiedChinese, "遞增 ▲") => "升序 ▲",
        (Language::English, "遞增 ▲") => "Ascending ▲",
        (Language::Japanese, "遞增 ▲") => "昇順 ▲",
        (Language::SimplifiedChinese, "遞減 ▼") => "降序 ▼",
        (Language::English, "遞減 ▼") => "Descending ▼",
        (Language::Japanese, "遞減 ▼") => "降順 ▼",
        (Language::SimplifiedChinese, "個項目") => "个项目",
        (Language::English, "個項目") => "items",
        (Language::Japanese, "個項目") => "項目",
        (Language::SimplifiedChinese, "檔案太大，已略過") => "文件过大，已跳过",
        (Language::English, "檔案太大，已略過") => "File is too large and was skipped",
        (Language::Japanese, "檔案太大，已略過") => {
            "ファイルが大きすぎるためスキップしました"
        }
        (Language::SimplifiedChinese, "已取消") => "已取消",
        (Language::English, "已取消") => "Cancelled",
        (Language::Japanese, "已取消") => "キャンセルしました",
        (Language::SimplifiedChinese, "壓縮檔解壓縮總量超過安全上限，已停止") => {
            "压缩文件解压总量超过安全上限，已停止"
        }
        (Language::English, "壓縮檔解壓縮總量超過安全上限，已停止") => {
            "Archive extraction exceeded the safety limit and was stopped"
        }
        (Language::Japanese, "壓縮檔解壓縮總量超過安全上限，已停止") => {
            "圧縮ファイルの展開量が上限を超えたため停止しました"
        }
        (Language::SimplifiedChinese, "壓縮檔的單一項目超過安全上限，已停止") => {
            "压缩文件中的单个项目超过安全上限，已停止"
        }
        (Language::English, "壓縮檔的單一項目超過安全上限，已停止") => {
            "A single archive entry exceeded the safety limit and was stopped"
        }
        (Language::Japanese, "壓縮檔的單一項目超過安全上限，已停止") => {
            "圧縮ファイル内の項目が上限を超えたため停止しました"
        }
        (Language::SimplifiedChinese, "壓縮檔內的圖片數量太多，已停止") => {
            "压缩文件中的图片数量过多，已停止"
        }
        (Language::English, "壓縮檔內的圖片數量太多，已停止") => {
            "Archive contains too many images and was stopped"
        }
        (Language::Japanese, "壓縮檔內的圖片數量太多，已停止") => {
            "圧縮ファイル内の画像が多すぎるため停止しました"
        }
        (Language::SimplifiedChinese, "壓縮檔解壓縮後太大，已停止") => {
            "压缩文件解压后过大，已停止"
        }
        (Language::English, "壓縮檔解壓縮後太大，已停止") => {
            "Extracted archive data is too large and was stopped"
        }
        (Language::Japanese, "壓縮檔解壓縮後太大，已停止") => {
            "展開後の圧縮ファイルが大きすぎるため停止しました"
        }
        (Language::SimplifiedChinese, "壓縮檔項目數超過安全上限，已停止") => {
            "压缩文件项目数超过安全上限，已停止"
        }
        (Language::English, "壓縮檔項目數超過安全上限，已停止") => {
            "Archive has too many entries and was stopped"
        }
        (Language::Japanese, "壓縮檔項目數超過安全上限，已停止") => {
            "圧縮ファイルの項目数が上限を超えたため停止しました"
        }
        (Language::SimplifiedChinese, "壓縮檔圖片數量超過安全上限，已停止") => {
            "压缩文件图片数量超过安全上限，已停止"
        }
        (Language::English, "壓縮檔圖片數量超過安全上限，已停止") => {
            "Archive image count exceeded the safety limit and was stopped"
        }
        (Language::Japanese, "壓縮檔圖片數量超過安全上限，已停止") => {
            "圧縮ファイル内の画像数が上限を超えたため停止しました"
        }
        (Language::SimplifiedChinese, "圖片檔案損毀，解碼時發生錯誤") => {
            "图片文件损坏，解码时发生错误"
        }
        (Language::English, "圖片檔案損毀，解碼時發生錯誤") => {
            "Image is damaged; a decoding error occurred"
        }
        (Language::Japanese, "圖片檔案損毀，解碼時發生錯誤") => {
            "画像が破損しているため、デコード中にエラーが発生しました"
        }
        (Language::SimplifiedChinese, "這個資料夾裡沒有支援的圖片") => {
            "此文件夹中没有受支持的图片"
        }
        (Language::English, "這個資料夾裡沒有支援的圖片") => {
            "No supported images in this folder"
        }
        (Language::Japanese, "這個資料夾裡沒有支援的圖片") => {
            "このフォルダーに対応する画像はありません"
        }
        (Language::SimplifiedChinese, "這個壓縮檔裡沒有支援的圖片") => {
            "此压缩文件中没有受支持的图片"
        }
        (Language::English, "這個壓縮檔裡沒有支援的圖片") => {
            "No supported images in this archive"
        }
        (Language::Japanese, "這個壓縮檔裡沒有支援的圖片") => {
            "この圧縮ファイルに対応する画像はありません"
        }
        (Language::SimplifiedChinese, "目前不支援這種壓縮格式，請先轉成 ZIP / CBZ") => {
            "暂不支持此压缩格式，请先转换为 ZIP / CBZ"
        }
        (Language::English, "目前不支援這種壓縮格式，請先轉成 ZIP / CBZ") => {
            "This archive format is not supported. Convert it to ZIP / CBZ first"
        }
        (Language::Japanese, "目前不支援這種壓縮格式，請先轉成 ZIP / CBZ") => {
            "この圧縮形式には対応していません。ZIP / CBZ に変換してください"
        }
        (Language::SimplifiedChinese, "不支援的檔案格式") => "不支持的文件格式",
        (Language::English, "不支援的檔案格式") => "Unsupported file format",
        (Language::Japanese, "不支援的檔案格式") => "未対応のファイル形式です",
        (Language::SimplifiedChinese, "這個檔案解壓縮後太大，已略過") => {
            "此文件解压后过大，已跳过"
        }
        (Language::English, "這個檔案解壓縮後太大，已略過") => {
            "File is too large after extraction and was skipped"
        }
        (Language::Japanese, "這個檔案解壓縮後太大，已略過") => {
            "展開後のファイルが大きすぎるためスキップしました"
        }
        (Language::SimplifiedChinese, "內部錯誤：暫存資料夾不存在") => {
            "内部错误：临时文件夹不存在"
        }
        (Language::English, "內部錯誤：暫存資料夾不存在") => {
            "Internal error: temporary folder is missing"
        }
        (Language::Japanese, "內部錯誤：暫存資料夾不存在") => {
            "内部エラー：一時フォルダーがありません"
        }
        (Language::SimplifiedChinese, "已清除閱覽紀錄與上次位置") => {
            "已清除阅读记录和上次位置"
        }
        (Language::English, "已清除閱覽紀錄與上次位置") => {
            "Reading history and last location cleared"
        }
        (Language::Japanese, "已清除閱覽紀錄與上次位置") => {
            "閲覧履歴と前回の場所を消去しました"
        }
        (Language::SimplifiedChinese, "解壓縮時發生內部錯誤（檔案可能已損毀）") => {
            "解压时发生内部错误（文件可能已损坏）"
        }
        (Language::English, "解壓縮時發生內部錯誤（檔案可能已損毀）") => {
            "Internal error during extraction (the file may be damaged)"
        }
        (Language::Japanese, "解壓縮時發生內部錯誤（檔案可能已損毀）") => {
            "展開中に内部エラーが発生しました（ファイルが破損している可能性があります）"
        }
        (Language::SimplifiedChinese, "解壓縮程序意外中止") => "解压程序意外中止",
        (Language::English, "解壓縮程序意外中止") => {
            "The extraction process stopped unexpectedly"
        }
        (Language::Japanese, "解壓縮程序意外中止") => "展開処理が予期せず停止しました",
        (Language::SimplifiedChinese, "暫停") => "暂停",
        (Language::English, "暫停") => "Pause",
        (Language::Japanese, "暫停") => "一時停止",
        (Language::SimplifiedChinese, "繼續") => "继续",
        (Language::English, "繼續") => "Resume",
        (Language::Japanese, "繼續") => "再開",
        (Language::SimplifiedChinese, "音量") => "音量",
        (Language::English, "音量") => "Volume",
        (Language::Japanese, "音量") => "音量",
        (Language::SimplifiedChinese, "切換局部放大鏡（中鍵）") => {
            "切换局部放大镜（中键）"
        }
        (Language::English, "切換局部放大鏡（中鍵）") => {
            "Toggle magnifier (middle mouse button)"
        }
        (Language::Japanese, "切換局部放大鏡（中鍵）") => {
            "部分拡大鏡を切り替え（マウス中ボタン）"
        }
        (Language::SimplifiedChinese, "請輸入 0.05 到 3600 秒的數字") => {
            "请输入 0.05 到 3600 秒之间的数字"
        }
        (Language::English, "請輸入 0.05 到 3600 秒的數字") => {
            "Enter a number from 0.05 to 3600 seconds"
        }
        (Language::Japanese, "請輸入 0.05 到 3600 秒的數字") => {
            "0.05～3600 秒の数値を入力してください"
        }
        (Language::SimplifiedChinese, "使用者資料夾") => "用户文件夹",
        (Language::English, "使用者資料夾") => "User Folder",
        (Language::Japanese, "使用者資料夾") => "ユーザーフォルダー",
        (Language::SimplifiedChinese, "桌面") => "桌面",
        (Language::English, "桌面") => "Desktop",
        (Language::Japanese, "桌面") => "デスクトップ",
        (Language::SimplifiedChinese, "下載") => "下载",
        (Language::English, "下載") => "Downloads",
        (Language::Japanese, "下載") => "ダウンロード",
        (Language::SimplifiedChinese, "文件") => "文档",
        (Language::English, "文件") => "Documents",
        (Language::Japanese, "文件") => "ドキュメント",
        (Language::SimplifiedChinese, "圖片") => "图片",
        (Language::English, "圖片") => "Pictures",
        (Language::Japanese, "圖片") => "画像",
        (Language::SimplifiedChinese, "影片") => "视频",
        (Language::English, "影片") => "Videos",
        (Language::Japanese, "影片") => "ビデオ",
        (Language::SimplifiedChinese, "音樂") => "音乐",
        (Language::English, "音樂") => "Music",
        (Language::Japanese, "音樂") => "ミュージック",
        (Language::SimplifiedChinese, "漫畫 / 圖片 / 影片 / 文件") => {
            "漫画 / 图片 / 视频 / 文档"
        }
        (Language::English, "漫畫 / 圖片 / 影片 / 文件") => {
            "Manga / Images / Videos / Documents"
        }
        (Language::Japanese, "漫畫 / 圖片 / 影片 / 文件") => "漫画 / 画像 / 動画 / 文書",
        (Language::SimplifiedChinese, "上一部影片") => "上一部视频",
        (Language::English, "上一部影片") => "Previous video",
        (Language::Japanese, "上一部影片") => "前の動画",
        (Language::SimplifiedChinese, "下一部影片") => "下一部视频",
        (Language::English, "下一部影片") => "Next video",
        (Language::Japanese, "下一部影片") => "次の動画",
        (Language::SimplifiedChinese, "已經是最後一部影片") => "已经是最后一部视频",
        (Language::English, "已經是最後一部影片") => "This is the last video",
        (Language::Japanese, "已經是最後一部影片") => "最後の動画です",
        (Language::SimplifiedChinese, "已經是第一部影片") => "已经是第一部视频",
        (Language::English, "已經是第一部影片") => "This is the first video",
        (Language::Japanese, "已經是第一部影片") => "最初の動画です",
        (Language::SimplifiedChinese, "無法開啟影片") => "无法打开视频",
        (Language::English, "無法開啟影片") => "Could not open video",
        (Language::Japanese, "無法開啟影片") => "動画を開けませんでした",
        (Language::SimplifiedChinese, "影片已開啟，但音訊裝置初始化失敗") => {
            "视频已打开，但音频设备初始化失败"
        }
        (Language::English, "影片已開啟，但音訊裝置初始化失敗") => {
            "Video opened, but audio device initialization failed"
        }
        (Language::Japanese, "影片已開啟，但音訊裝置初始化失敗") => {
            "動画を開きましたが、オーディオデバイスを初期化できません"
        }
        (Language::SimplifiedChinese, "開啟") => "打开",
        (Language::English, "開啟") => "Open",
        (Language::Japanese, "開啟") => "開く",
        (Language::SimplifiedChinese, "刪除") => "删除",
        (Language::English, "刪除") => "Delete",
        (Language::Japanese, "刪除") => "削除",
        (Language::SimplifiedChinese, "剪下") => "剪切",
        (Language::English, "剪下") => "Cut",
        (Language::Japanese, "剪下") => "切り取り",
        (Language::SimplifiedChinese, "複製") => "复制",
        (Language::English, "複製") => "Copy",
        (Language::Japanese, "複製") => "コピー",
        (Language::SimplifiedChinese, "貼上") => "粘贴",
        (Language::English, "貼上") => "Paste",
        (Language::Japanese, "貼上") => "貼り付け",
        (Language::SimplifiedChinese, "刪除確認") => "删除确认",
        (Language::English, "刪除確認") => "Confirm Delete",
        (Language::Japanese, "刪除確認") => "削除の確認",
        (Language::SimplifiedChinese, "要把下列項目移到資源回收桶嗎？") => {
            "要把以下项目移到回收站吗？"
        }
        (Language::English, "要把下列項目移到資源回收桶嗎？") => {
            "Move this item to the Recycle Bin?"
        }
        (Language::Japanese, "要把下列項目移到資源回收桶嗎？") => {
            "この項目をごみ箱に移動しますか？"
        }
        (Language::SimplifiedChinese, "路徑過長，無法移到資源回收桶") => {
            "路径过长，无法移到回收站"
        }
        (Language::English, "路徑過長，無法移到資源回收桶") => {
            "The path is too long to move to the Recycle Bin"
        }
        (Language::Japanese, "路徑過長，無法移到資源回收桶") => {
            "パスが長すぎるため、ごみ箱に移動できません"
        }
        (Language::SimplifiedChinese, "目前只有 Windows 與 macOS 版支援移到資源回收桶") => {
            "目前只有 Windows 和 macOS 版支持移到回收站"
        }
        (Language::English, "目前只有 Windows 與 macOS 版支援移到資源回收桶") => {
            "Moving to the Recycle Bin is only supported on Windows and macOS"
        }
        (Language::Japanese, "目前只有 Windows 與 macOS 版支援移到資源回收桶") => {
            "ごみ箱への移動は Windows と macOS 版のみ対応しています"
        }
        (Language::SimplifiedChinese, "要把下列項目移到垃圾桶嗎？") => {
            "要把以下项目移到废纸篓吗？"
        }
        (Language::English, "要把下列項目移到垃圾桶嗎？") => {
            "Move this item to the Trash?"
        }
        (Language::Japanese, "要把下列項目移到垃圾桶嗎？") => {
            "この項目をゴミ箱に移動しますか？"
        }
        (Language::SimplifiedChinese, "來源已經不存在") => "来源已不存在",
        (Language::English, "來源已經不存在") => "The source no longer exists",
        (Language::Japanese, "來源已經不存在") => "元の項目が存在しません",
        (Language::SimplifiedChinese, "不能把資料夾貼到它自己裡面") => {
            "不能把文件夹粘贴到它自己里面"
        }
        (Language::English, "不能把資料夾貼到它自己裡面") => {
            "Cannot paste a folder into itself"
        }
        (Language::Japanese, "不能把資料夾貼到它自己裡面") => {
            "フォルダーをそれ自身の中に貼り付けることはできません"
        }
        (Language::SimplifiedChinese, "這個版本不支援 AV1 影片") => {
            "这个版本不支持 AV1 视频"
        }
        (Language::English, "這個版本不支援 AV1 影片") => {
            "This version does not support AV1 video"
        }
        (Language::Japanese, "這個版本不支援 AV1 影片") => {
            "このバージョンは AV1 動画に対応していません"
        }
        (Language::SimplifiedChinese, "解碼器長時間沒有輸出畫面") => {
            "解码器长时间没有输出画面"
        }
        (Language::English, "解碼器長時間沒有輸出畫面") => {
            "The decoder produced no picture for a long time"
        }
        (Language::Japanese, "解碼器長時間沒有輸出畫面") => {
            "デコーダーが長時間映像を出力しませんでした"
        }
        (Language::SimplifiedChinese, "資料夾層數太深") => "文件夹层数太深",
        (Language::English, "資料夾層數太深") => "Folder nesting is too deep",
        (Language::Japanese, "資料夾層數太深") => "フォルダーの階層が深すぎます",
        (Language::SimplifiedChinese, "佈景主題") => "主题",
        (Language::English, "佈景主題") => "Theme",
        (Language::Japanese, "佈景主題") => "テーマ",
        (Language::SimplifiedChinese, "淺色") => "浅色",
        (Language::English, "淺色") => "Light",
        (Language::Japanese, "淺色") => "ライト",
        (Language::SimplifiedChinese, "深色") => "深色",
        (Language::English, "深色") => "Dark",
        (Language::Japanese, "深色") => "ダーク",
        (Language::SimplifiedChinese, "隨系統") => "跟随系统",
        (Language::English, "隨系統") => "System",
        (Language::Japanese, "隨系統") => "システムに従う",
        (Language::SimplifiedChinese, "濾鏡") => "滤镜",
        (Language::English, "濾鏡") => "Filter",
        (Language::Japanese, "濾鏡") => "フィルター",
        (Language::SimplifiedChinese, "啟用濾鏡") => "启用滤镜",
        (Language::English, "啟用濾鏡") => "Enable filter",
        (Language::Japanese, "啟用濾鏡") => "フィルターを有効にする",
        (Language::SimplifiedChinese, "縮放") => "缩放",
        (Language::English, "縮放") => "Scale",
        (Language::Japanese, "縮放") => "拡大縮小",
        (Language::SimplifiedChinese, "寬度") => "宽度",
        (Language::English, "寬度") => "Width",
        (Language::Japanese, "寬度") => "幅",
        (Language::SimplifiedChinese, "長度") => "长度",
        (Language::English, "長度") => "Height",
        (Language::Japanese, "長度") => "高さ",
        (Language::SimplifiedChinese, "調整尺寸基準") => "调整尺寸基准",
        (Language::English, "調整尺寸基準") => "Resize by",
        (Language::Japanese, "調整尺寸基準") => "サイズ変更の基準",
        (Language::SimplifiedChinese, "寬,長") => "宽,长",
        (Language::English, "寬,長") => "Width, height",
        (Language::Japanese, "寬,長") => "幅・高さ",
        (Language::SimplifiedChinese, "寬") => "宽",
        (Language::English, "寬") => "Width",
        (Language::Japanese, "寬") => "幅",
        (Language::SimplifiedChinese, "長") => "长",
        (Language::English, "長") => "Height",
        (Language::Japanese, "長") => "高さ",
        (Language::SimplifiedChinese, "調整尺寸濾鏡") => "调整尺寸滤镜",
        (Language::English, "調整尺寸濾鏡") => "Resize filter",
        (Language::Japanese, "調整尺寸濾鏡") => "サイズ変更フィルター",
        (Language::SimplifiedChinese, "相近像素演算法") => "相近像素算法",
        (Language::English, "相近像素演算法") => "Nearest neighbor",
        (Language::Japanese, "相近像素演算法") => "ニアレストネイバー法",
        (Language::SimplifiedChinese, "HALFTONE演算法") => "HALFTONE算法",
        (Language::English, "HALFTONE演算法") => "HALFTONE",
        (Language::Japanese, "HALFTONE演算法") => "HALFTONE法",
        (Language::SimplifiedChinese, "平均像素演算法") => "平均像素算法",
        (Language::English, "平均像素演算法") => "Box average",
        (Language::Japanese, "平均像素演算法") => "平均画素法",
        (Language::SimplifiedChinese, "Lanczos3演算法") => "Lanczos3算法",
        (Language::English, "Lanczos3演算法") => "Lanczos3",
        (Language::Japanese, "Lanczos3演算法") => "Lanczos3法",
        (Language::SimplifiedChinese, "三次補間演算法") => "三次插值算法",
        (Language::English, "三次補間演算法") => "Bicubic",
        (Language::Japanese, "三次補間演算法") => "バイキュービック法",
        (Language::SimplifiedChinese, "線性補正演算法") => "线性插值算法",
        (Language::English, "線性補正演算法") => "Bilinear",
        (Language::Japanese, "線性補正演算法") => "バイリニア法",
        (Language::SimplifiedChinese, "平均像素演算法+弱銳利化") => {
            "平均像素算法+弱锐化"
        }
        (Language::English, "平均像素演算法+弱銳利化") => "Box average + light sharpen",
        (Language::Japanese, "平均像素演算法+弱銳利化") => "平均画素法+弱シャープ",
        (Language::SimplifiedChinese, "平均像素演算法+強銳利化") => {
            "平均像素算法+强锐化"
        }
        (Language::English, "平均像素演算法+強銳利化") => "Box average + strong sharpen",
        (Language::Japanese, "平均像素演算法+強銳利化") => "平均画素法+強シャープ",
        (Language::SimplifiedChinese, "動畫、影片與 PDF 不套用濾鏡") => {
            "动画、视频与 PDF 不套用滤镜"
        }
        (Language::English, "動畫、影片與 PDF 不套用濾鏡") => {
            "Not applied to animations, videos or PDFs"
        }
        (Language::Japanese, "動畫、影片與 PDF 不套用濾鏡") => {
            "アニメーション・動画・PDF には適用されません"
        }
        (Language::SimplifiedChinese, "縮放比例（Ctrl+滾輪調整，Ctrl+0 還原）") => {
            "缩放比例（Ctrl+滚轮调整，Ctrl+0 还原）"
        }
        (Language::English, "縮放比例（Ctrl+滾輪調整，Ctrl+0 還原）") => {
            "Zoom (Ctrl+wheel to change, Ctrl+0 to reset)"
        }
        (Language::Japanese, "縮放比例（Ctrl+滾輪調整，Ctrl+0 還原）") => {
            "拡大率（Ctrl+ホイールで変更、Ctrl+0 で元に戻す）"
        }
        (Language::SimplifiedChinese, "內部錯誤：ZIP 快取不存在") => {
            "内部错误：ZIP 缓存不存在"
        }
        (Language::English, "內部錯誤：ZIP 快取不存在") => {
            "Internal error: ZIP cache is missing"
        }
        (Language::Japanese, "內部錯誤：ZIP 快取不存在") => {
            "内部エラー：ZIP キャッシュがありません"
        }
        (Language::SimplifiedChinese, "內部錯誤：PDF 頁面需直接繪製") => {
            "内部错误：PDF 页面需直接绘制"
        }
        (Language::English, "內部錯誤：PDF 頁面需直接繪製") => {
            "Internal error: PDF pages must be rendered directly"
        }
        (Language::Japanese, "內部錯誤：PDF 頁面需直接繪製") => {
            "内部エラー：PDF のページは直接描画する必要があります"
        }
        (Language::SimplifiedChinese, "PDF 頁碼超出範圍") => "PDF 页码超出范围",
        (Language::SimplifiedChinese, "PSD 檔案損毀") => "PSD 文件损坏",
        (Language::English, "PSD 檔案損毀") => "The PSD file is damaged",
        (Language::Japanese, "PSD 檔案損毀") => "PSD ファイルが破損しています",
        (Language::SimplifiedChinese, "不支援的 PSD 色彩模式") => "不支持的 PSD 颜色模式",
        (Language::English, "不支援的 PSD 色彩模式") => "Unsupported PSD color mode",
        (Language::Japanese, "不支援的 PSD 色彩模式") => {
            "対応していない PSD カラーモードです"
        }
        (Language::SimplifiedChinese, "JPEG XL 檔案損毀或不支援") => {
            "JPEG XL 文件损坏或不受支持"
        }
        (Language::English, "JPEG XL 檔案損毀或不支援") => {
            "The JPEG XL file is damaged or unsupported"
        }
        (Language::Japanese, "JPEG XL 檔案損毀或不支援") => {
            "JPEG XL ファイルが破損しているか、対応していません"
        }
        (Language::SimplifiedChinese, "AVIF 檔案損毀或不支援") => "AVIF 文件损坏或不受支持",
        (Language::English, "AVIF 檔案損毀或不支援") => {
            "The AVIF file is damaged or unsupported"
        }
        (Language::Japanese, "AVIF 檔案損毀或不支援") => {
            "AVIF ファイルが破損しているか、対応していません"
        }
        (Language::SimplifiedChinese, "SVG 檔案損毀或不支援") => "SVG 文件损坏或不受支持",
        (Language::English, "SVG 檔案損毀或不支援") => {
            "The SVG file is damaged or unsupported"
        }
        (Language::Japanese, "SVG 檔案損毀或不支援") => {
            "SVG ファイルが破損しているか、対応していません"
        }
        (Language::SimplifiedChinese, "CLIP 檔案沒有可顯示的預覽圖") => {
            "CLIP 文件没有可显示的预览图"
        }
        (Language::English, "CLIP 檔案沒有可顯示的預覽圖") => {
            "The CLIP file has no preview image to show"
        }
        (Language::Japanese, "CLIP 檔案沒有可顯示的預覽圖") => {
            "CLIP ファイルに表示できるプレビュー画像がありません"
        }
        (Language::English, "PDF 頁碼超出範圍") => "PDF page number is out of range",
        (Language::Japanese, "PDF 頁碼超出範圍") => "PDF のページ番号が範囲外です",
        (Language::SimplifiedChinese, "PDF 頁面損毀，繪製時發生錯誤") => {
            "PDF 页面损坏，绘制时发生错误"
        }
        (Language::English, "PDF 頁面損毀，繪製時發生錯誤") => {
            "The PDF page is damaged and could not be rendered"
        }
        (Language::Japanese, "PDF 頁面損毀，繪製時發生錯誤") => {
            "PDF のページが破損しているため、描画できませんでした"
        }
        (Language::SimplifiedChinese, "讀取頁面時發生內部錯誤（檔案可能已損毀）") => {
            "读取页面时发生内部错误（文件可能已损坏）"
        }
        (Language::English, "讀取頁面時發生內部錯誤（檔案可能已損毀）") => {
            "An internal error occurred while loading the page (the file may be damaged)"
        }
        (Language::Japanese, "讀取頁面時發生內部錯誤（檔案可能已損毀）") => {
            "ページの読み込み中に内部エラーが発生しました（ファイルが破損している可能性があります）"
        }
        (Language::SimplifiedChinese, "PDF 檔案在載入前已變更，請重新開啟") => {
            "PDF 文件在加载前已更改，请重新打开"
        }
        (Language::English, "PDF 檔案在載入前已變更，請重新開啟") => {
            "The PDF file changed before it was loaded. Please open it again."
        }
        (Language::Japanese, "PDF 檔案在載入前已變更，請重新開啟") => {
            "読み込み前に PDF ファイルが変更されました。もう一度開いてください"
        }
        (Language::SimplifiedChinese, "PDF 檔案損毀，讀取時發生錯誤") => {
            "PDF 文件损坏，读取时发生错误"
        }
        (Language::English, "PDF 檔案損毀，讀取時發生錯誤") => {
            "The PDF file is damaged and could not be read"
        }
        (Language::Japanese, "PDF 檔案損毀，讀取時發生錯誤") => {
            "PDF ファイルが破損しているため、読み込めませんでした"
        }
        (Language::SimplifiedChinese, "PDF 載入回傳了非 PDF 書本") => {
            "PDF 加载返回了非 PDF 书本"
        }
        (Language::English, "PDF 載入回傳了非 PDF 書本") => {
            "Internal error: loading the PDF returned a non-PDF book"
        }
        (Language::Japanese, "PDF 載入回傳了非 PDF 書本") => {
            "内部エラー：PDF の読み込みで PDF 以外のブックが返されました"
        }
        (Language::SimplifiedChinese, "PDF 檔案在解析期間已變更，結果未快取") => {
            "PDF 文件在解析期间已更改，结果未缓存"
        }
        (Language::English, "PDF 檔案在解析期間已變更，結果未快取") => {
            "The PDF file changed while it was being parsed; the result was not cached"
        }
        (Language::Japanese, "PDF 檔案在解析期間已變更，結果未快取") => {
            "解析中に PDF ファイルが変更されたため、結果はキャッシュされませんでした"
        }
        (Language::SimplifiedChinese, "壓縮檔裡不顯示的檔案總量太大，已停止") => {
            "压缩文件中不显示的文件总量太大，已停止"
        }
        (Language::English, "壓縮檔裡不顯示的檔案總量太大，已停止") => {
            "The archive contains too much non-image data; stopped"
        }
        (Language::Japanese, "壓縮檔裡不顯示的檔案總量太大，已停止") => {
            "圧縮ファイル内の表示しないファイルの合計が大きすぎるため、中止しました"
        }
        (Language::SimplifiedChinese, "內部錯誤：ZIP 不需要解壓縮到暫存") => {
            "内部错误：ZIP 不需要解压到临时文件夹"
        }
        (Language::English, "內部錯誤：ZIP 不需要解壓縮到暫存") => {
            "Internal error: ZIP files are not extracted to a temporary folder"
        }
        (Language::Japanese, "內部錯誤：ZIP 不需要解壓縮到暫存") => {
            "内部エラー：ZIP は一時フォルダーに展開しません"
        }
        (Language::SimplifiedChinese, "PDF 裡沒有可讀取的頁面") => {
            "PDF 中没有可读取的页面"
        }
        (Language::English, "PDF 裡沒有可讀取的頁面") => "The PDF has no readable pages",
        (Language::Japanese, "PDF 裡沒有可讀取的頁面") => {
            "PDF に読み込めるページがありません"
        }
        (Language::SimplifiedChinese, "PDF 頁數超過安全上限，已停止") => {
            "PDF 页数超过安全上限，已停止"
        }
        (Language::English, "PDF 頁數超過安全上限，已停止") => {
            "The PDF exceeds the safe page limit; stopped"
        }
        (Language::Japanese, "PDF 頁數超過安全上限，已停止") => {
            "PDF のページ数が安全上限を超えたため、中止しました"
        }
        (Language::SimplifiedChinese, "頁碼超出範圍") => "页码超出范围",
        (Language::English, "頁碼超出範圍") => "Page number is out of range",
        (Language::Japanese, "頁碼超出範圍") => "ページ番号が範囲外です",
        (Language::SimplifiedChinese, "找不到壓縮檔路徑") => "找不到压缩文件路径",
        (Language::English, "找不到壓縮檔路徑") => "Archive path not found",
        (Language::Japanese, "找不到壓縮檔路徑") => "圧縮ファイルのパスが見つかりません",
        (Language::SimplifiedChinese, "PDF 頁面不是圖片檔案") => "PDF 页面不是图片文件",
        (Language::English, "PDF 頁面不是圖片檔案") => "The PDF page is not an image file",
        (Language::Japanese, "PDF 頁面不是圖片檔案") => {
            "PDF のページは画像ファイルではありません"
        }
        (Language::SimplifiedChinese, "PDF 背景載入佇列無法使用") => {
            "PDF 后台加载队列不可用"
        }
        (Language::English, "PDF 背景載入佇列無法使用") => {
            "The PDF background loading queue is unavailable"
        }
        (Language::Japanese, "PDF 背景載入佇列無法使用") => {
            "PDF のバックグラウンド読み込みキューを使用できません"
        }
        (Language::SimplifiedChinese, "解碼器發生內部錯誤") => "解码器发生内部错误",
        (Language::English, "解碼器發生內部錯誤") => "internal decoder error",
        (Language::Japanese, "解碼器發生內部錯誤") => {
            "デコーダーで内部エラーが発生しました"
        }
        (Language::SimplifiedChinese, "讀不到影片資訊") => "读不到视频信息",
        (Language::English, "讀不到影片資訊") => "Cannot read video information",
        (Language::Japanese, "讀不到影片資訊") => "動画情報を読み取れません",
        (Language::SimplifiedChinese, "這部影片無法播放（解碼器發生內部錯誤）") => {
            "这部视频无法播放（解码器发生内部错误）"
        }
        (Language::English, "這部影片無法播放（解碼器發生內部錯誤）") => {
            "This video cannot be played (internal decoder error)"
        }
        (Language::Japanese, "這部影片無法播放（解碼器發生內部錯誤）") => {
            "この動画は再生できません（デコーダーで内部エラーが発生しました）"
        }
        (Language::SimplifiedChinese, "編碼") => "编码",
        (Language::English, "編碼") => "Encoding",
        (Language::Japanese, "編碼") => "文字コード",
        (Language::SimplifiedChinese, "自動偵測") => "自动检测",
        (Language::English, "自動偵測") => "Auto",
        (Language::Japanese, "自動偵測") => "自動判定",
        (Language::SimplifiedChinese, "字數") => "字数",
        (Language::English, "字數") => "Characters",
        (Language::Japanese, "字數") => "文字数",
        (Language::SimplifiedChinese, "上一份文件") => "上一份文档",
        (Language::English, "上一份文件") => "Previous document",
        (Language::Japanese, "上一份文件") => "前の文書",
        (Language::SimplifiedChinese, "下一份文件") => "下一份文档",
        (Language::English, "下一份文件") => "Next document",
        (Language::Japanese, "下一份文件") => "次の文書",
        (Language::SimplifiedChinese, "文件內容太大，已停止") => "文档内容过大，已停止",
        (Language::English, "文件內容太大，已停止") => {
            "The document is too large; stopped"
        }
        (Language::Japanese, "文件內容太大，已停止") => {
            "文書の内容が大きすぎるため、中止しました"
        }
        (Language::SimplifiedChinese, "文件檔案損毀或不支援") => "文档损坏或不受支持",
        (Language::English, "文件檔案損毀或不支援") => {
            "The document is damaged or not supported"
        }
        (Language::Japanese, "文件檔案損毀或不支援") => {
            "文書ファイルが破損しているか、対応していません"
        }
        (Language::SimplifiedChinese, "文件有密碼保護，無法開啟") => {
            "文档受密码保护，无法打开"
        }
        (Language::English, "文件有密碼保護，無法開啟") => {
            "The document is password-protected and cannot be opened"
        }
        (Language::Japanese, "文件有密碼保護，無法開啟") => {
            "パスワードで保護されているため、文書を開けません"
        }
        (Language::SimplifiedChinese, "不支援 Word 95 以前的 .doc 檔案，請另存為 .docx") => {
            "不支持 Word 95 及更早版本的 .doc 文件，请另存为 .docx"
        }
        (Language::English, "不支援 Word 95 以前的 .doc 檔案，請另存為 .docx") => {
            "Word 95 and earlier .doc files are not supported; save the file as .docx"
        }
        (Language::Japanese, "不支援 Word 95 以前的 .doc 檔案，請另存為 .docx") => {
            "Word 95 以前の .doc ファイルには対応していません。.docx で保存し直してください"
        }
        (Language::SimplifiedChinese, "不支援 RTF 格式，請另存為 .docx") => {
            "不支持 RTF 格式，请另存为 .docx"
        }
        (Language::English, "不支援 RTF 格式，請另存為 .docx") => {
            "RTF is not supported; save the file as .docx"
        }
        (Language::Japanese, "不支援 RTF 格式，請另存為 .docx") => {
            "RTF 形式には対応していません。.docx で保存し直してください"
        }
        (Language::SimplifiedChinese, "讀取文件時發生內部錯誤（檔案可能已損毀）") => {
            "读取文档时发生内部错误（文件可能已损坏）"
        }
        (Language::English, "讀取文件時發生內部錯誤（檔案可能已損毀）") => {
            "Internal error while reading the document (the file may be damaged)"
        }
        (Language::Japanese, "讀取文件時發生內部錯誤（檔案可能已損毀）") => {
            "文書の読み込み中に内部エラーが発生しました（ファイルが破損している可能性があります）"
        }
        _ => traditional,
    }
}

/// 程式產生的完整訊息（繁體中文原文）。`localize_message` 遇到完全相同的字串時用 `tr()` 翻譯；
/// 單元測試會檢查每一句都有英文與日文翻譯，新增訊息時記得加進來。
const LOCALIZED_MESSAGES: &[&str] = &[
    "檔案太大，已略過",
    "已取消",
    "壓縮檔解壓縮總量超過安全上限，已停止",
    "壓縮檔的單一項目超過安全上限，已停止",
    "壓縮檔內的圖片數量太多，已停止",
    "壓縮檔解壓縮後太大，已停止",
    "壓縮檔項目數超過安全上限，已停止",
    "壓縮檔圖片數量超過安全上限，已停止",
    "圖片檔案損毀，解碼時發生錯誤",
    "這個資料夾裡沒有支援的圖片",
    "這個壓縮檔裡沒有支援的圖片",
    "目前不支援這種壓縮格式，請先轉成 ZIP / CBZ",
    "不支援的檔案格式",
    "這個檔案解壓縮後太大，已略過",
    "內部錯誤：暫存資料夾不存在",
    "已經是最後一個，沒有下一個檔案 / 資料夾了",
    "已經是第一個，沒有上一個檔案 / 資料夾了",
    "已經是最後一個，沒有下一個資料夾了",
    "已經是第一個，沒有上一個資料夾了",
    "沒有可顯示的畫格",
    "尚未開啟任何檔案",
    "背景解碼執行緒已停止",
    "解壓縮時發生內部錯誤（檔案可能已損毀）",
    "解壓縮程序意外中止",
    "已清除閱覽紀錄與上次位置",
    "請輸入 0.05 到 3600 秒的數字",
    "無法開啟影片",
    "影片已開啟，但音訊裝置初始化失敗",
    "已經是最後一部影片",
    "已經是第一部影片",
    "路徑過長，無法移到資源回收桶",
    "目前只有 Windows 與 macOS 版支援移到資源回收桶",
    "來源已經不存在",
    "不能把資料夾貼到它自己裡面",
    "資料夾層數太深",
    "這個版本不支援 AV1 影片",
    "解碼器長時間沒有輸出畫面",
    "內部錯誤：ZIP 快取不存在",
    "內部錯誤：PDF 頁面需直接繪製",
    "PDF 頁碼超出範圍",
    "PSD 檔案損毀",
    "不支援的 PSD 色彩模式",
    "JPEG XL 檔案損毀或不支援",
    "AVIF 檔案損毀或不支援",
    "CLIP 檔案沒有可顯示的預覽圖",
    "SVG 檔案損毀或不支援",
    "PDF 頁面損毀，繪製時發生錯誤",
    "讀取頁面時發生內部錯誤（檔案可能已損毀）",
    "PDF 檔案在載入前已變更，請重新開啟",
    "PDF 檔案損毀，讀取時發生錯誤",
    "PDF 載入回傳了非 PDF 書本",
    "PDF 檔案在解析期間已變更，結果未快取",
    "壓縮檔裡不顯示的檔案總量太大，已停止",
    "內部錯誤：ZIP 不需要解壓縮到暫存",
    "PDF 裡沒有可讀取的頁面",
    "PDF 頁數超過安全上限，已停止",
    "頁碼超出範圍",
    "找不到壓縮檔路徑",
    "PDF 頁面不是圖片檔案",
    "PDF 背景載入佇列無法使用",
    "解碼器發生內部錯誤",
    "讀不到影片資訊",
    "這部影片無法播放（解碼器發生內部錯誤）",
    "文件內容太大，已停止",
    "文件檔案損毀或不支援",
    "文件有密碼保護，無法開啟",
    "不支援 Word 95 以前的 .doc 檔案，請另存為 .docx",
    "不支援 RTF 格式，請另存為 .docx",
    "讀取文件時發生內部錯誤（檔案可能已損毀）",
];

/// Translate application-generated status and error strings at the UI boundary.
/// File paths and decoder/library details are retained verbatim.
fn localize_message(language: Language, message: &str) -> String {
    if let Some(n) = message
        .strip_suffix(" 個項目")
        .and_then(|n| n.parse::<usize>().ok())
    {
        return item_count_text(language, n);
    }
    for key in LOCALIZED_MESSAGES {
        if message == *key {
            return tr(language, key).to_string();
        }
    }
    // 檔案管理（刪除、剪下、複製、貼上）的訊息：前綴翻譯，後面的細節再翻一次
    for (prefix, translated) in [
        (
            "已移到資源回收桶：",
            [
                "已移到回收站：",
                "Moved to the Recycle Bin: ",
                "ごみ箱に移動しました：",
            ],
        ),
        (
            "已移到垃圾桶：",
            [
                "已移到废纸篓：",
                "Moved to the Trash: ",
                "ゴミ箱に移動しました：",
            ],
        ),
        (
            "無法刪除：",
            ["无法删除：", "Cannot delete: ", "削除できません："],
        ),
        ("已複製：", ["已复制：", "Copied: ", "コピーしました："]),
        ("影片資訊：", ["视频信息：", "Video info: ", "動画情報："]),
        ("已剪下：", ["已剪切：", "Cut: ", "切り取りました："]),
        ("已貼上：", ["已粘贴：", "Pasted: ", "貼り付けました："]),
        (
            "無法貼上：",
            ["无法粘贴：", "Cannot paste: ", "貼り付けできません："],
        ),
    ] {
        if let Some(detail) = message.strip_prefix(prefix) {
            let localized_prefix = match language {
                Language::TraditionalChinese => prefix,
                Language::SimplifiedChinese => translated[0],
                Language::English => translated[1],
                Language::Japanese => translated[2],
            };
            return format!("{localized_prefix}{}", localize_message(language, detail));
        }
    }
    for prefix in ["無法開啟影片：", "影片已開啟，但音訊裝置初始化失敗："] {
        if let Some(detail) = message.strip_prefix(prefix) {
            return format!(
                "{}: {}",
                tr(language, prefix.trim_end_matches('：')),
                localize_message(language, detail)
            );
        }
    }
    if let Some(dimensions) = message.strip_prefix("圖片尺寸過大（") {
        if let Some(dimensions) = dimensions.strip_suffix("），已略過") {
            return match language {
                Language::TraditionalChinese => format!("圖片尺寸過大（{dimensions}），已略過"),
                Language::SimplifiedChinese => format!("图片尺寸过大（{dimensions}），已跳过"),
                Language::English => {
                    format!("Image dimensions are too large ({dimensions}); skipped")
                }
                Language::Japanese => {
                    format!("画像サイズが大きすぎます（{dimensions}）。スキップしました")
                }
            };
        }
    }
    if let Some(rest) = message.strip_prefix("第 ") {
        if let Some((number, detail)) = rest.split_once(" 頁讀取失敗：") {
            let detail = localize_message(language, detail);
            return match language {
                Language::TraditionalChinese => format!("第 {number} 頁讀取失敗：{detail}"),
                Language::SimplifiedChinese => format!("第 {number} 页读取失败：{detail}"),
                Language::English => format!("Failed to load page {number}: {detail}"),
                Language::Japanese => {
                    format!("{number} ページ目の読み込みに失敗しました：{detail}")
                }
            };
        }
    }
    for (prefix, translated) in [
        (
            "無法建立暫存資料夾：",
            [
                "无法创建临时文件夹：",
                "Cannot create temporary folder: ",
                "一時フォルダーを作成できません：",
            ],
        ),
        (
            "寫入暫存檔失敗：",
            [
                "写入临时文件失败：",
                "Failed to write temporary file: ",
                "一時ファイルの書き込みに失敗しました：",
            ],
        ),
        (
            "無法讀取 7z：",
            ["无法读取 7z：", "Cannot read 7z: ", "7z を読み込めません："],
        ),
        (
            "解壓縮 7z 失敗：",
            [
                "解压 7z 失败：",
                "Failed to extract 7z: ",
                "7z の展開に失敗しました：",
            ],
        ),
        (
            "無法讀取 RAR：",
            [
                "无法读取 RAR：",
                "Cannot read RAR: ",
                "RAR を読み込めません：",
            ],
        ),
        (
            "讀取 RAR 失敗：",
            [
                "读取 RAR 失败：",
                "Failed to read RAR: ",
                "RAR の読み込みに失敗しました：",
            ],
        ),
        (
            "解壓縮 RAR 失敗：",
            [
                "解压 RAR 失败：",
                "Failed to extract RAR: ",
                "RAR の展開に失敗しました：",
            ],
        ),
        (
            "無法開啟檔案：",
            [
                "无法打开文件：",
                "Cannot open file: ",
                "ファイルを開けません：",
            ],
        ),
        (
            "無法檢查 PDF 檔案：",
            [
                "无法检查 PDF 文件：",
                "Cannot check PDF file: ",
                "PDF ファイルを確認できません：",
            ],
        ),
        (
            "無法重新檢查 PDF 檔案：",
            [
                "无法重新检查 PDF 文件：",
                "Cannot recheck PDF file: ",
                "PDF ファイルを再確認できません：",
            ],
        ),
        (
            "無法讀取 PDF：",
            [
                "无法读取 PDF：",
                "Cannot read PDF: ",
                "PDF を読み込めません：",
            ],
        ),
        (
            "無法讀取 ZIP：",
            [
                "无法读取 ZIP：",
                "Cannot read ZIP: ",
                "ZIP を読み込めません：",
            ],
        ),
        (
            "圖片尺寸過大（",
            [
                "图片尺寸过大（",
                "Image dimensions are too large (",
                "画像サイズが大きすぎます（",
            ],
        ),
    ] {
        if let Some(detail) = message.strip_prefix(prefix) {
            let localized_prefix = match language {
                Language::TraditionalChinese => prefix,
                Language::SimplifiedChinese => translated[0],
                Language::English => translated[1],
                Language::Japanese => translated[2],
            };
            return format!("{localized_prefix}{detail}");
        }
    }
    message.to_string()
}

/// 佈景主題。Light＝沿用原本的外觀（egui 預設的淺色外觀），Dark＝近黑色，System＝跟隨系統。
#[derive(Clone, Copy, PartialEq, Default)]
enum ThemeChoice {
    #[default]
    Light,
    Dark,
    System,
}

impl ThemeChoice {
    fn code(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::System => "system",
        }
    }

    fn from_code(code: &str) -> Self {
        match code {
            "dark" => Self::Dark,
            "system" => Self::System,
            _ => Self::Light,
        }
    }
}

/// 近黑色的深色外觀：以 egui 的深色為底，把背景與按鈕底色都壓到接近黑色。
fn near_black_visuals() -> egui::Visuals {
    let gray = egui::Color32::from_gray;
    let mut v = egui::Visuals::dark();
    v.panel_fill = gray(8);
    v.window_fill = gray(14);
    v.window_stroke = egui::Stroke::new(1.0_f32, gray(48));
    v.extreme_bg_color = gray(0);
    v.faint_bg_color = gray(16);
    v.code_bg_color = gray(22);
    v.widgets.noninteractive.bg_fill = gray(14);
    v.widgets.noninteractive.weak_bg_fill = gray(14);
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, gray(40));
    v.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, gray(165));
    v.widgets.inactive.bg_fill = gray(30);
    v.widgets.inactive.weak_bg_fill = gray(24);
    v.widgets.hovered.bg_fill = gray(48);
    v.widgets.hovered.weak_bg_fill = gray(40);
    v.widgets.active.bg_fill = gray(64);
    v.widgets.active.weak_bg_fill = gray(56);
    v.widgets.open.bg_fill = gray(24);
    v.widgets.open.weak_bg_fill = gray(24);
    v
}

/// 啟動時呼叫一次：設定「深色」那一組外觀為近黑色。
/// 「淺色」那一組刻意不動，維持 egui 預設的淺色外觀（也就是這個程式一直以來在淺色模式下的樣子）；
/// 實際用哪一組由 `apply_theme_choice` 決定。
fn install_theme_visuals(ctx: &egui::Context) {
    ctx.set_visuals_of(egui::Theme::Dark, near_black_visuals());
}

fn apply_theme_choice(ctx: &egui::Context, choice: ThemeChoice) {
    ctx.set_theme(match choice {
        ThemeChoice::Light => egui::ThemePreference::Light,
        ThemeChoice::Dark => egui::ThemePreference::Dark,
        ThemeChoice::System => egui::ThemePreference::System,
    });
}

#[derive(Default)]
struct State {
    last_dir: Option<String>,
    /// 每本書的閱讀進度：路徑 → (頁碼, 最近使用序號)。序號越大越新，超過上限時淘汰最舊的。
    pos: HashMap<String, (usize, u64)>,
    pos_seq: u64,
    spread: Option<bool>,
    rtl: Option<bool>,
    cover_alone: Option<bool>,
    fit: Option<Fit>,
    sort_key: Option<SortKey>,
    sort_asc: Option<bool>,
    show_sidebar: Option<bool>,
    tree_height: Option<f32>,
    tree_expanded: HashSet<String>,
    language: Language,
    theme: ThemeChoice,
    /// 影片音量（0.0～1.0）；換影片或重開程式後沿用
    video_volume: Option<f32>,
    /// 側邊欄是否顯示濾鏡面板（「檢視」選單）
    show_filter: Option<bool>,
    /// 濾鏡面板的高度（拖曳分隔線調整）
    filter_panel_height: Option<f32>,
    /// 整個介面的縮放倍率（Ctrl+Shift+加減號）
    ui_zoom: Option<f32>,
    /// 圖片縮放濾鏡的設定
    filter: FilterSettings,
    /// 放大鏡倍率與大小（「檢視 → 放大鏡設定」）
    magnifier_zoom: Option<f32>,
    magnifier_size: Option<f32>,
    /// 樹狀資料夾是否跟隨目前位置展開（預設開啟）
    tree_follow: Option<bool>,
    /// 我的最愛（依加入順序）
    favorites: Vec<PathBuf>,
    /// 側邊欄是否顯示我的最愛面板，以及面板高度
    show_favorites: Option<bool>,
    favorites_height: Option<f32>,
    /// 文字文件的文字大小（%）
    document_zoom: Option<u32>,
}

fn state_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(PathBuf::from)?
        .join("Library")
        .join("Application Support");
    #[cfg(not(target_os = "macos"))]
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("RY_MangaReader").join("state.txt"))
}

enum StateWriteMsg {
    Write(PathBuf, Vec<u8>),
    Flush(Sender<()>),
}

/// 設定檔的背景寫入執行緒。寫檔（含 fsync）在慢速硬碟或有防毒軟體時可能要幾十毫秒到數秒，
/// 不能放在畫面更新的執行緒上；連續多次存檔時只寫最新的一份。
fn state_writer() -> &'static Option<Mutex<Sender<StateWriteMsg>>> {
    static WRITER: std::sync::OnceLock<Option<Mutex<Sender<StateWriteMsg>>>> =
        std::sync::OnceLock::new();
    WRITER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<StateWriteMsg>();
        let spawned = std::thread::Builder::new()
            .name("state-writer".to_string())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    let mut batch = vec![first];
                    while let Ok(next) = rx.try_recv() {
                        batch.push(next);
                    }
                    let mut latest: Option<(PathBuf, Vec<u8>)> = None;
                    let mut acks: Vec<Sender<()>> = Vec::new();
                    for message in batch {
                        match message {
                            StateWriteMsg::Write(path, contents) => latest = Some((path, contents)),
                            StateWriteMsg::Flush(ack) => acks.push(ack),
                        }
                    }
                    if let Some((path, contents)) = latest {
                        if let Err(error) = write_state_atomically(&path, &contents) {
                            eprintln!("[settings] failed to save {}: {error}", path.display());
                        }
                    }
                    for ack in acks {
                        let _ = ack.send(());
                    }
                }
            });
        spawned.ok().map(|_| Mutex::new(tx))
    })
}

fn queue_state_write(path: PathBuf, contents: Vec<u8>) {
    if let Some(writer) = state_writer() {
        if let Ok(tx) = writer.lock() {
            match tx.send(StateWriteMsg::Write(path, contents)) {
                Ok(()) => return,
                Err(mpsc::SendError(StateWriteMsg::Write(path, contents))) => {
                    // 背景執行緒不在了：退回同步寫入，至少不要遺失設定
                    if let Err(error) = write_state_atomically(&path, &contents) {
                        eprintln!("[settings] failed to save {}: {error}", path.display());
                    }
                    return;
                }
                Err(_) => return,
            }
        }
    }
    if let Err(error) = write_state_atomically(&path, &contents) {
        eprintln!("[settings] failed to save {}: {error}", path.display());
    }
}

/// 結束程式前呼叫：等背景執行緒把排隊中的設定寫完（最多等 3 秒）。
fn flush_state_writes() {
    if let Some(writer) = state_writer() {
        let (ack_tx, ack_rx) = mpsc::channel::<()>();
        let sent = writer
            .lock()
            .map(|tx| tx.send(StateWriteMsg::Flush(ack_tx)).is_ok())
            .unwrap_or(false);
        if sent {
            let _ = ack_rx.recv_timeout(Duration::from_secs(3));
        }
    }
}

fn write_state_atomically(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "settings path has no parent",
        )
    })?;
    std::fs::create_dir_all(parent)?;

    // Keep the temporary file beside the target so persist() cannot cross filesystems.
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    let write_result = temporary
        .write_all(contents)
        .and_then(|()| temporary.as_file_mut().flush())
        .and_then(|()| temporary.as_file().sync_all());
    if let Err(error) = write_result {
        if let Err(cleanup_error) = temporary.close() {
            eprintln!(
                "[settings] failed to remove temporary settings file after write failure: {cleanup_error}"
            );
        }
        return Err(error);
    }

    let persisted = match temporary.persist(path) {
        Ok(file) => file,
        Err(error) => {
            let persist_error = error.error;
            if let Err(cleanup_error) = error.file.close() {
                eprintln!(
                    "[settings] failed to remove temporary settings file after replacement failure: {cleanup_error}"
                );
            }
            return Err(persist_error);
        }
    };
    drop(persisted);

    // Persist the directory entry update on Unix after the atomic rename.
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;

    Ok(())
}

const POS_LIMIT: usize = 20_000; // 最多記住幾本書的閱讀進度

impl State {
    /// 記錄某本書讀到第幾頁，並標成「最近使用」。
    fn touch_pos(&mut self, key: String, page: usize) {
        self.pos_seq += 1;
        self.pos.insert(key, (page, self.pos_seq));
        if self.pos.len() > POS_LIMIT + 1000 {
            self.trim_pos();
        }
    }

    /// 超過上限時，淘汰最久沒用的進度紀錄。
    fn trim_pos(&mut self) {
        if self.pos.len() <= POS_LIMIT {
            return;
        }
        let mut items: Vec<(u64, String)> = self
            .pos
            .iter()
            .map(|(key, (_, seq))| (*seq, key.clone()))
            .collect();
        items.sort_unstable();
        let excess = items.len() - POS_LIMIT;
        for (_, key) in items.into_iter().take(excess) {
            self.pos.remove(&key);
        }
    }

    fn clear_reading_history(&mut self) {
        self.pos.clear();
        self.last_dir = None;
        self.tree_expanded.clear();
        self.save();
    }

    fn load() -> State {
        let Some(path) = state_path() else {
            return State::default();
        };
        // 設定檔正常只有幾 KB；超過 4 MiB 視為損毀，直接忽略，避免被塞爆記憶體
        if std::fs::metadata(&path)
            .map(|m| m.len() > 4 << 20)
            .unwrap_or(false)
        {
            return State::default();
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            return State::default();
        };
        State::parse(&text)
    }

    /// 設定檔內容 → State。和磁碟讀寫分開，單元測試才能直接驗證讀寫是否對稱。
    fn parse(text: &str) -> State {
        let mut st = State::default();
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('\t') {
                match k {
                    "dir" => st.last_dir = Some(v.to_string()),
                    "spread" => st.spread = v.parse().ok(),
                    "rtl" => st.rtl = v.parse().ok(),
                    "cover_alone" => st.cover_alone = v.parse().ok(),
                    "fit" => {
                        st.fit = match v {
                            "window" => Some(Fit::Window),
                            "width" => Some(Fit::Width),
                            "original" => Some(Fit::Original),
                            _ => None,
                        }
                    }
                    "sort_key" => {
                        st.sort_key = match v {
                            "name" => Some(SortKey::Name),
                            "type" => Some(SortKey::Type),
                            "modified" => Some(SortKey::Modified),
                            "size" => Some(SortKey::Size),
                            _ => None,
                        }
                    }
                    "sort_asc" => st.sort_asc = v.parse().ok(),
                    "show_sidebar" => st.show_sidebar = v.parse().ok(),
                    "tree_height" => {
                        st.tree_height = v.parse::<f32>().ok().filter(|n| n.is_finite())
                    }
                    "tree_open" => {
                        if st.tree_expanded.len() < 100_000 {
                            st.tree_expanded.insert(v.to_string());
                        }
                    }
                    "language" => st.language = Language::from_code(v),
                    "theme" => st.theme = ThemeChoice::from_code(v),
                    "show_filter" => st.show_filter = v.parse().ok(),
                    "ui_zoom" => {
                        st.ui_zoom = v
                            .parse::<f32>()
                            .ok()
                            .filter(|n| n.is_finite())
                            .map(|n| n.clamp(UI_ZOOM_MIN, UI_ZOOM_MAX))
                    }
                    "filter_panel_height" => {
                        st.filter_panel_height = v.parse::<f32>().ok().filter(|n| n.is_finite())
                    }
                    "tree_follow" => st.tree_follow = v.parse().ok(),
                    "document_zoom" => {
                        st.document_zoom = v
                            .parse::<u32>()
                            .ok()
                            .map(|n| n.clamp(document_view::ZOOM_MIN, document_view::ZOOM_MAX))
                    }
                    "favorite" => {
                        let path = PathBuf::from(v);
                        if !v.is_empty()
                            && st.favorites.len() < FAVORITES_LIMIT
                            && !st.favorites.iter().any(|f| same_path(f, &path))
                        {
                            st.favorites.push(path);
                        }
                    }
                    "show_favorites" => st.show_favorites = v.parse().ok(),
                    "favorites_height" => {
                        st.favorites_height = v.parse::<f32>().ok().filter(|n| n.is_finite())
                    }
                    "magnifier_zoom" => {
                        st.magnifier_zoom = v
                            .parse::<f32>()
                            .ok()
                            .filter(|n| n.is_finite())
                            .map(|n| n.clamp(MAGNIFIER_ZOOM_MIN, MAGNIFIER_ZOOM_MAX))
                    }
                    "magnifier_size" => {
                        st.magnifier_size = v
                            .parse::<f32>()
                            .ok()
                            .filter(|n| n.is_finite())
                            .map(|n| n.clamp(MAGNIFIER_SIZE_MIN, MAGNIFIER_SIZE_MAX))
                    }
                    "filter_enabled" => st.filter.enabled = v.parse().unwrap_or(st.filter.enabled),
                    "tone_enabled" => {
                        st.filter.tone_enabled = v.parse().unwrap_or(st.filter.tone_enabled)
                    }
                    "tone_brightness" => {
                        st.filter.brightness = v.parse().unwrap_or(st.filter.brightness)
                    }
                    "tone_contrast" => st.filter.contrast = v.parse().unwrap_or(st.filter.contrast),
                    "tone_gamma" => st.filter.gamma = v.parse().unwrap_or(st.filter.gamma),
                    "tone_auto_levels" => {
                        st.filter.auto_levels = v.parse().unwrap_or(st.filter.auto_levels)
                    }
                    "filter_scale" => st.filter.scale = v.parse().unwrap_or(st.filter.scale),
                    "filter_width" => st.filter.width = v.parse().unwrap_or(st.filter.width),
                    "filter_height" => st.filter.height = v.parse().unwrap_or(st.filter.height),
                    "filter_basis" => {
                        st.filter.basis = FilterBasis::from_code(v).unwrap_or(st.filter.basis)
                    }
                    "filter_algo" => {
                        st.filter.algo = FilterAlgo::from_code(v).unwrap_or(st.filter.algo)
                    }
                    "video_volume" => {
                        st.video_volume = v
                            .parse::<f32>()
                            .ok()
                            .filter(|n| n.is_finite())
                            .map(|n| n.clamp(0.0, 1.0))
                    }
                    _ => {
                        if let Ok(n) = k.parse::<usize>() {
                            // 檔案裡的順序就是「舊 → 新」，依序載入就會得到正確的新舊序號
                            st.touch_pos(v.to_string(), n);
                        }
                    }
                }
            }
        }
        st.trim_pos();
        st.filter = st.filter.clamped();
        st
    }

    fn save(&self) {
        let Some(path) = state_path() else { return };
        queue_state_write(path, self.serialize().into_bytes());
    }

    /// State → 設定檔內容（`parse` 的反向）。
    fn serialize(&self) -> String {
        let mut out = String::new();
        if let Some(d) = &self.last_dir {
            out.push_str(&format!("dir\t{d}\n"));
        }
        if let Some(v) = self.spread {
            out.push_str(&format!("spread\t{v}\n"));
        }
        if let Some(v) = self.rtl {
            out.push_str(&format!("rtl\t{v}\n"));
        }
        if let Some(v) = self.cover_alone {
            out.push_str(&format!("cover_alone\t{v}\n"));
        }
        if let Some(v) = self.fit {
            let value = match v {
                Fit::Window => "window",
                Fit::Width => "width",
                Fit::Original => "original",
            };
            out.push_str(&format!("fit\t{value}\n"));
        }
        if let Some(v) = self.sort_key {
            let value = match v {
                SortKey::Name => "name",
                SortKey::Type => "type",
                SortKey::Modified => "modified",
                SortKey::Size => "size",
            };
            out.push_str(&format!("sort_key\t{value}\n"));
        }
        if let Some(v) = self.sort_asc {
            out.push_str(&format!("sort_asc\t{v}\n"));
        }
        if let Some(v) = self.show_sidebar {
            out.push_str(&format!("show_sidebar\t{v}\n"));
        }
        if let Some(v) = self.tree_height.filter(|n| n.is_finite()) {
            out.push_str(&format!("tree_height\t{v}\n"));
        }
        for path in &self.favorites {
            // 每行一筆，路徑裡有換行或 Tab 就無法正確讀回，這種路徑不存
            let s = path.to_string_lossy();
            if !s.contains(['\n', '\r', '\t']) {
                out.push_str(&format!("favorite\t{s}\n"));
            }
        }
        if let Some(v) = self.show_favorites {
            out.push_str(&format!("show_favorites\t{v}\n"));
        }
        if let Some(v) = self.favorites_height.filter(|n| n.is_finite()) {
            out.push_str(&format!("favorites_height\t{v}\n"));
        }
        let mut expanded: Vec<&String> = self.tree_expanded.iter().collect();
        expanded.sort_unstable();
        for path in expanded {
            out.push_str(&format!("tree_open\t{path}\n"));
        }
        out.push_str(&format!("language\t{}\n", self.language.code()));
        out.push_str(&format!("theme\t{}\n", self.theme.code()));
        if let Some(v) = self.video_volume.filter(|n| n.is_finite()) {
            out.push_str(&format!("video_volume\t{}\n", v.clamp(0.0, 1.0)));
        }
        if let Some(v) = self.show_filter {
            out.push_str(&format!("show_filter\t{v}\n"));
        }
        if let Some(v) = self.filter_panel_height.filter(|n| n.is_finite()) {
            out.push_str(&format!("filter_panel_height\t{v}\n"));
        }
        if let Some(v) = self.ui_zoom.filter(|n| n.is_finite()) {
            out.push_str(&format!("ui_zoom\t{v}\n"));
        }
        if let Some(v) = self.tree_follow {
            out.push_str(&format!("tree_follow\t{v}\n"));
        }
        if let Some(v) = self.document_zoom {
            out.push_str(&format!("document_zoom\t{v}\n"));
        }
        if let Some(v) = self.magnifier_zoom.filter(|n| n.is_finite()) {
            out.push_str(&format!("magnifier_zoom\t{v}\n"));
        }
        if let Some(v) = self.magnifier_size.filter(|n| n.is_finite()) {
            out.push_str(&format!("magnifier_size\t{v}\n"));
        }
        let filter = self.filter.clamped();
        out.push_str(&format!("filter_enabled\t{}\n", filter.enabled));
        out.push_str(&format!("filter_scale\t{}\n", filter.scale));
        out.push_str(&format!("filter_width\t{}\n", filter.width));
        out.push_str(&format!("filter_height\t{}\n", filter.height));
        out.push_str(&format!("filter_basis\t{}\n", filter.basis.code()));
        out.push_str(&format!("filter_algo\t{}\n", filter.algo.code()));
        out.push_str(&format!("tone_enabled\t{}\n", filter.tone_enabled));
        out.push_str(&format!("tone_brightness\t{}\n", filter.brightness));
        out.push_str(&format!("tone_contrast\t{}\n", filter.contrast));
        out.push_str(&format!("tone_gamma\t{}\n", filter.gamma));
        out.push_str(&format!("tone_auto_levels\t{}\n", filter.auto_levels));
        // 依「最近使用」由舊到新寫出，下次載入就能還原新舊順序
        let mut recent: Vec<(&String, &(usize, u64))> = self.pos.iter().collect();
        recent.sort_by_key(|(_, (_, seq))| *seq);
        for (path, (page, _)) in recent {
            out.push_str(&format!("{page}\t{path}\n"));
        }
        out
    }
}

// ───────────────────────── 應用程式 ─────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Fit {
    Window,
    Width,
    Original,
}

enum Nav {
    Left,
    Right,
}

/// 切換到相鄰來源時指定開啟頁面。
#[derive(Clone, Copy)]
enum NavStart {
    First,
}

/// 資料夾掃描完成後要選取哪一個項目
struct PendingSelect {
    name: Option<String>,
    /// 只比對資料夾（回上一層時，同名的檔案不算）
    folder_only: bool,
    /// 找不到名稱時，改選這個位置附近的項目
    fallback_index: Option<usize>,
}

/// 掃描資料夾時，畫面執行緒最多等這麼久。本機資料夾通常在這之內完成，行為和以前同步掃描一樣；
/// 網路磁碟或超大資料夾則改成背景完成，畫面不會凍結。
const BROWSE_SCAN_SYNC_WAIT: Duration = Duration::from_millis(150);

/// 「剪下／複製」記住的是要複製還是搬移
#[derive(Clone, Copy, PartialEq)]
enum ClipMode {
    Copy,
    Cut,
}

/// 等待使用者確認的刪除要求
struct DeleteRequest {
    /// 要刪除的項目（預覽模式可以多選；閱讀模式只有目前這一個）
    paths: Vec<PathBuf>,
    /// 顯示給使用者看的名稱：一個項目時是檔名，多個時是「N 個項目」
    name: String,
    /// 是不是在閱讀模式按 Delete 鍵觸發的（成功後要自動切到下一項）
    from_reading: bool,
}

enum UiAction {
    /// 開啟檔案（圖片 / 壓縮檔）
    Open(PathBuf),
    /// 刪除（移到資源回收桶，會先詢問）；可以一次多個
    Delete(Vec<PathBuf>),
    /// 剪下
    Cut(Vec<PathBuf>),
    /// 複製
    Copy(Vec<PathBuf>),
    /// 貼到目前瀏覽的資料夾
    Paste,
    /// 切到某個資料夾的縮圖瀏覽
    Browse(PathBuf),
    /// 關閉目前開啟的檔案，回到縮圖
    CloseBook,
    /// 跳到目前檔案的第 N 頁（從 0 起算）
    GotoPage(usize),
    AddFavorites(Vec<PathBuf>),
    RemoveFavorites(Vec<PathBuf>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Playback {
    Stopped,
    Forward,
    Reverse,
    PausedForward,
    PausedReverse,
}

#[derive(Clone, PartialEq, Eq)]
struct PlaybackKey {
    book: Option<PathBuf>,
    pages: Vec<usize>,
    reverse: bool,
    spread: bool,
}

struct Loading {
    rx: Receiver<LoadMsg>,
    path: PathBuf,
    count: usize,
    cancel: Arc<AtomicBool>,
    finished: bool,
}

impl Drop for Loading {
    fn drop(&mut self) {
        // 關閉這本書、或改開別的檔案時，通知背景的解壓縮工作中止
        if !self.finished
            && self
                .path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
        {
            pdf_debug!("PDF_LOAD_CANCELLED file={}", pdf_file_name(&self.path));
        }
        self.cancel.store(true, SeqCst);
    }
}

struct App {
    // 閱讀
    book: Option<Book>,
    book_path: Option<PathBuf>,
    /// Folder media order includes both images and videos; videos split image spreads.
    folder_media: Vec<FileEntry>,
    folder_media_pos: Option<usize>,
    page: usize,
    cache: HashMap<usize, Slot>,
    /// 背景讀取失敗的頁面：(失敗時間, 已重試次數)。暫時性的失敗（檔案被別的程式短暫鎖住等）會自動重試。
    failed_info: HashMap<usize, (Instant, u8)>,
    spread: bool,
    rtl: bool,
    cover_alone: bool,
    fit: Fit,
    fullscreen: bool,
    status: String,
    state: State,
    saved_page: usize,
    last_title: String,
    last_scroll_page: usize,
    loading: Option<Loading>,
    pdf_cache: Arc<PdfParseCache>,
    pdf_loader: PdfLoader,
    // 瀏覽（資料夾樹 / 檔案清單 / 縮圖）
    show_sidebar: bool,
    browse_dir: Option<PathBuf>,
    entries: Vec<FileEntry>,
    sort: SortSpec,
    tree_roots: Vec<TreeNode>,
    /// 背景執行緒偵測磁碟機的結果（偵測完成後併入 `tree_roots`）
    drive_roots_rx: Option<Receiver<Vec<TreeNode>>>,
    thumbs: HashMap<PathBuf, Thumb>,
    thumb_gen: Arc<AtomicU64>,
    job_queue: Arc<JobQueue<ThumbJob>>,
    res_rx: Receiver<ThumbResult>,
    /// 鍵盤游標所在的項目（方向鍵移動的起點）；有選取時它一定也在 `selection` 裡
    selected_thumb: Option<usize>,
    /// 預覽模式選取的項目（Ctrl／Shift 點選或框選可以選多個）
    selection: BTreeSet<usize>,
    /// Shift+點選時，範圍選取的起點
    select_anchor: Option<usize>,
    /// 框選中：起點（相對於縮圖區內容左上角）與開始框選前就已選取的項目
    rubber_band: Option<(egui::Vec2, BTreeSet<usize>)>,
    search_query: String,
    /// 壓縮檔內搜尋結果的快取：(搜尋字串, 書的代號, 符合的頁碼)
    archive_filter: Option<(String, u64, Arc<Vec<usize>>)>,
    /// 「關於」視窗的磁碟縮圖快取統計：(更新時間, 檔案數, 大小)
    about_stats: Option<(Instant, u64, usize, u64)>,
    thumbnail_disk_cache: ThumbnailDiskCache,
    magnifier_active: bool,
    playback: Playback,
    playback_interval: Duration,
    playback_due: Option<Instant>,
    playback_key: Option<PlaybackKey>,
    playback_settings_open: bool,
    magnifier_settings_open: bool,
    /// 「檢視 → 圖片資訊」視窗
    info_open: bool,
    /// 影片檔案大小的快取（資訊視窗每一幀都會畫，不要每次都讀磁碟）
    info_file_size: Option<(PathBuf, Option<u64>)>,
    /// 樹狀資料夾正在展開到的位置與開始時間
    tree_reveal: Option<(PathBuf, Instant)>,
    /// 上次跟隨時的 (閱讀中的書, 瀏覽中的資料夾)，改變時才重新跟隨
    tree_follow_key: (Option<PathBuf>, Option<PathBuf>),
    /// 樹狀資料夾目前標示的位置（閱讀資料夾時是那個資料夾，閱讀壓縮檔或影片時是所在資料夾）
    tree_location: Option<PathBuf>,
    /// 在樹狀資料夾上點的節點：本來就看得到，不必再捲動過去
    tree_clicked: Option<PathBuf>,
    /// 側邊欄顯示我的最愛面板
    show_favorites: bool,
    /// 我的最愛各項目的種類（`None` = 找不到），以及上次檢查的時間
    favorites_kinds: Option<(Instant, Vec<Option<EntryKind>>)>,
    /// 最後在我的最愛面板點選的項目。面板有焦點時 Delete 只從清單移除，不刪除檔案
    favorites_focus: Option<PathBuf>,
    /// 上一幀我的最愛面板的範圍；在面板外按下滑鼠就取消焦點
    favorites_rect: Option<egui::Rect>,
    playback_interval_text: String,
    playback_error: Option<String>,
    about_open: bool,
    thumb_size: f32,
    // 連續閱讀（自動切換上一個 / 下一個壓縮檔或資料夾）
    nav_start: Option<NavStart>,
    last_switch: Option<Instant>,
    notice: Option<(String, Instant)>,
    /// 預覽模式「剪下／複製」的項目（程式內部的剪貼簿，只在這個程式裡貼上）
    file_clipboard: Option<(Vec<PathBuf>, ClipMode)>,
    /// 等待使用者按「刪除」確認的項目
    pending_delete: Option<DeleteRequest>,
    // GIF 動畫播放時鐘
    anim_start: Instant,
    anim_page: usize,
    anim_started: bool,
    // 縮圖鍵盤操作
    thumb_cols: usize,
    scroll_to_selected: bool,
    // 左下檔案清單：上次已經捲動到哪一列（避免每幀都重設捲動位置）
    list_seen: usize,
    // 背景解碼頁面
    page_tx: Sender<PageJob>,
    page_rx: Receiver<PageResult>,
    page_gen: Arc<AtomicU64>,
    view_page: Arc<AtomicUsize>,
    last_view: Vec<(PageTexture, egui::Vec2)>,
    /// 背景掃描中的資料夾（網路磁碟或很大的資料夾）；掃完前 `entries` 是空的
    browse_scan: Option<Receiver<Vec<FileEntry>>>,
    /// 掃描完成後要選取的項目（例如回上一層時選取剛離開的資料夾）
    pending_select: Option<PendingSelect>,
    // 獨立影片播放器；不放進 Book，避免沿用圖片翻頁與動畫控制。
    video_player: Option<egui_video::Player>,
    /// 閱讀中的文字文件；和影片一樣不放進 Book，因為沒有「頁」的概念
    document: Option<document_view::DocumentView>,
    audio_device: Option<egui_video::AudioDevice>,
    egui_ctx: egui::Context,
    video_seek_repeat: Option<(egui::Key, Instant)>,
    /// 按住方向鍵快速倒退時，使用者「真正想去」的時間點（毫秒）；放開後會精準跳過去
    video_seek_hold_target: Option<i64>,
    /// 目前的影片音量（0.0～1.0）：開新影片時套用，使用者調整後會寫進設定檔
    video_volume: f32,
    // 延遲寫入閱讀進度（避免每翻一頁就寫一次硬碟）
    save_due: Option<Instant>,
    /// 側邊欄是否顯示濾鏡面板
    show_filter: bool,
    /// 「調整介面大小」拉桿拖曳中的數值（放開才套用）
    ui_zoom_pending: Option<u32>,
    /// 濾鏡設定最後一次變動的時間。停手一小段時間後才重新解碼，拖曳滑桿時不會每一幀都重解
    filter_changed_at: Option<Instant>,
    /// 閱讀畫面的縮放比例（%）；100 = 目前縮放模式的預設大小
    reader_zoom: u32,
    /// 上一次套用縮放比例時的縮放模式：切換符合視窗／寬度／原始大小時回到 100%
    zoom_fit: Fit,
    /// Ctrl+滾輪累積量（觸控板一次只送一點點，累積滿一格才縮放一次）
    zoom_wheel_accum: f32,
    /// 閱讀畫面捲動區上一幀的捲動位置；縮放時用它讓滑鼠下的位置保持不動
    reader_scroll_offset: egui::Vec2,
    /// 下一幀要套用的捲動位置（縮放後重新定位）
    reader_scroll_target: Option<egui::Vec2>,
}

impl App {
    fn start_playback(&mut self, reverse: bool) {
        if self.book.is_none() {
            return;
        }
        self.playback = if reverse {
            Playback::Reverse
        } else {
            Playback::Forward
        };
        self.playback_due = None;
        self.playback_key = None;
        self.anim_start = Instant::now();
        self.anim_page = self.page;
        self.anim_started = false;
    }

    fn stop_playback(&mut self) {
        self.playback = Playback::Stopped;
        self.playback_due = None;
        self.playback_key = None;
    }

    fn playback_button(&mut self) {
        if self.book.is_none() {
            return;
        }
        self.playback = match self.playback {
            Playback::Forward => Playback::PausedForward,
            Playback::Reverse => Playback::PausedReverse,
            Playback::PausedForward => Playback::Forward,
            Playback::PausedReverse => Playback::Reverse,
            Playback::Stopped => Playback::Forward,
        };
        if matches!(self.playback, Playback::Forward | Playback::Reverse) {
            self.playback_due = None;
            self.playback_key = None;
            self.anim_start = Instant::now();
            self.anim_page = self.page;
            self.anim_started = false;
        } else {
            self.playback_due = None;
        }
    }

    /// 快速鍵 P（正向）/ Ctrl+P（反向）：每個方向各自在「播放 ⇄ 暫停」之間切換。
    /// 目前是另一個方向（或已停止）時，直接改成這個方向開始播放。
    fn playback_toggle(&mut self, reverse: bool) {
        if self.book.is_none() {
            return;
        }
        let (running, paused) = if reverse {
            (Playback::Reverse, Playback::PausedReverse)
        } else {
            (Playback::Forward, Playback::PausedForward)
        };
        if self.playback == running {
            self.playback = paused;
            self.playback_due = None;
        } else if self.playback == paused {
            // 繼續播放：和按下「繼續」按鈕時一樣，重新計時
            self.playback = running;
            self.playback_due = None;
            self.playback_key = None;
            self.anim_start = Instant::now();
            self.anim_page = self.page;
            self.anim_started = false;
        } else {
            self.start_playback(reverse);
        }
    }

    fn new(arg: Option<PathBuf>, ctx: egui::Context) -> App {
        let state = State::load();
        apply_theme_choice(&ctx, state.theme);
        // egui 內建的 Ctrl+0／Ctrl+加減號會縮放整個介面；這些按鍵改給閱讀畫面與縮圖使用，
        // 介面縮放改成 Ctrl+Shift+加減號／0（見 `handle_ui_zoom_keys`）
        ctx.options_mut(|options| options.zoom_with_keyboard = false);
        if let Some(zoom) = state.ui_zoom {
            ctx.set_zoom_factor(zoom);
        }
        set_name_encoding_hint(state.language);
        let drive_roots_rx = spawn_drive_probe();
        let mut tree_roots = tree_roots_fast();
        if drive_roots_rx.is_none() {
            // 背景執行緒起不來時才在這裡同步偵測
            tree_roots.extend(tree_drive_roots());
        }
        let spread = state.spread.unwrap_or(false);
        let rtl = state.rtl.unwrap_or(true);
        let cover_alone = state.cover_alone.unwrap_or(true);
        let fit = state.fit.unwrap_or(Fit::Window);
        let show_sidebar = state.show_sidebar.unwrap_or(true);
        let show_filter = state.show_filter.unwrap_or(false);
        let show_favorites = state.show_favorites.unwrap_or(false);
        let video_volume = state.video_volume.unwrap_or(0.5).clamp(0.0, 1.0);
        let sort = SortSpec {
            key: state.sort_key.unwrap_or(SortKey::Name),
            asc: state.sort_asc.unwrap_or(true),
        };
        let thumb_gen = Arc::new(AtomicU64::new(0));
        let thumbnail_disk_cache = ThumbnailDiskCache::new();
        let (job_queue, res_rx) =
            spawn_thumb_workers(ctx.clone(), thumb_gen.clone(), thumbnail_disk_cache.clone());
        let page_gen = Arc::new(AtomicU64::new(0));
        let view_page = Arc::new(AtomicUsize::new(0));
        let (page_tx, page_rx) =
            spawn_page_workers(ctx.clone(), page_gen.clone(), view_page.clone());
        let pdf_cache = Arc::new(PdfParseCache::new());
        let pdf_loader = PdfLoader::new(pdf_cache.clone());
        let audio_device = match egui_video::AudioDevice::new() {
            Ok(device) => Some(device),
            Err(error) => {
                eprintln!("[audio] SDL initialization failed: {error}");
                None
            }
        };
        let start_dir = state
            .last_dir
            .as_ref()
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .or_else(|| known_folder(&["Pictures", "圖片"]))
            .or_else(home_dir)
            .unwrap_or_else(|| PathBuf::from("."));

        let mut app = App {
            book: None,
            book_path: None,
            folder_media: Vec::new(),
            folder_media_pos: None,
            page: 0,
            cache: HashMap::new(),
            failed_info: HashMap::new(),
            spread,
            rtl,
            cover_alone,
            fit,
            fullscreen: false,
            status: String::new(),
            state,
            saved_page: usize::MAX,
            last_title: String::new(),
            last_scroll_page: usize::MAX,
            loading: None,
            pdf_cache,
            pdf_loader,
            show_sidebar,
            browse_dir: None,
            entries: Vec::new(),
            sort,
            tree_roots,
            drive_roots_rx,
            thumbs: HashMap::new(),
            thumb_gen,
            job_queue,
            res_rx,
            selected_thumb: None,
            selection: BTreeSet::new(),
            select_anchor: None,
            rubber_band: None,
            search_query: String::new(),
            archive_filter: None,
            about_stats: None,
            thumbnail_disk_cache,
            magnifier_active: false,
            playback: Playback::Stopped,
            playback_interval: Duration::from_secs(1),
            playback_due: None,
            playback_key: None,
            playback_settings_open: false,
            magnifier_settings_open: false,
            info_open: false,
            info_file_size: None,
            tree_reveal: None,
            tree_follow_key: (None, None),
            tree_location: None,
            tree_clicked: None,
            show_favorites,
            favorites_kinds: None,
            favorites_focus: None,
            favorites_rect: None,
            playback_interval_text: "1.0".to_string(),
            playback_error: None,
            about_open: false,
            thumb_size: THUMB_SIZE_DEFAULT,
            nav_start: None,
            last_switch: None,
            notice: None,
            file_clipboard: None,
            pending_delete: None,
            anim_start: Instant::now(),
            anim_page: usize::MAX,
            anim_started: false,
            thumb_cols: 1,
            scroll_to_selected: false,
            list_seen: usize::MAX,
            page_tx,
            page_rx,
            page_gen,
            view_page,
            last_view: Vec::new(),
            browse_scan: None,
            pending_select: None,
            video_player: None,
            document: None,
            audio_device,
            egui_ctx: ctx,
            video_seek_repeat: None,
            video_seek_hold_target: None,
            video_volume,
            save_due: None,
            show_filter,
            ui_zoom_pending: None,
            filter_changed_at: None,
            reader_zoom: 100,
            zoom_fit: fit,
            zoom_wheel_accum: 0.0,
            reader_scroll_offset: egui::Vec2::ZERO,
            reader_scroll_target: None,
        };
        app.remember_preferences();
        app.set_browse_dir(start_dir);
        if let Some(p) = arg {
            app.open_path(p);
        }
        app
    }

    fn book_len(&self) -> usize {
        self.book.as_ref().map(|b| b.len()).unwrap_or(0)
    }

    /// 正在閱讀（書、影片或文字文件），不是在預覽模式
    fn reading(&self) -> bool {
        self.book.is_some() || self.video_player.is_some() || self.document.is_some()
    }

    /// 在背景執行緒讀取文字文件；`forced` 是使用者指定的編碼
    fn start_open_document(&mut self, path: PathBuf, forced: Option<&'static str>) {
        self.nav_start = None;
        let (tx, rx) = mpsc::channel();
        let worker_path = path.clone();
        let hint = NAME_ENCODING_HINT.load(AtomicOrdering::Relaxed);
        let ctx = self.egui_ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("document-load".to_string())
            // 走訪巢狀的 XML 是遞迴的；層數有上限，堆疊給寬一點確保夠用
            .stack_size(16 << 20)
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let doc = document::load(&worker_path, forced, hint)?;
                    document_view::prepare_fonts(&doc);
                    Ok(Box::new(doc))
                }))
                .unwrap_or_else(|_| Err("讀取文件時發生內部錯誤（檔案可能已損毀）".to_string()));
                let _ = tx.send(LoadMsg::Document(result, forced));
                ctx.request_repaint();
            });
        if let Err(error) = spawned {
            self.status = format!("無法開啟檔案：{error}");
            return;
        }
        self.loading = Some(Loading {
            rx,
            path,
            count: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            finished: false,
        });
        self.status.clear();
    }

    fn install_document(
        &mut self,
        doc: document::Document,
        path: PathBuf,
        forced: Option<&'static str>,
    ) {
        self.persist_document();
        self.close_book();
        self.folder_media.clear();
        self.folder_media_pos = None;
        document_view::apply_pending_fonts(&self.egui_ctx);
        let position = self
            .state
            .pos
            .get(path.to_string_lossy().as_ref())
            .map_or(0, |(position, _)| *position);
        if let Some(dir) = path.parent() {
            self.set_browse_dir(dir.to_path_buf());
        }
        self.book_path = Some(path.clone());
        self.document = Some(document_view::DocumentView::new(
            path, doc, forced, position,
        ));
        self.info_file_size = None;
        self.list_seen = usize::MAX;
        self.egui_ctx.request_repaint();
    }

    /// 記住文字文件讀到哪裡
    fn persist_document(&mut self) {
        let Some(view) = &self.document else { return };
        let position = view.position();
        if position != self.saved_page {
            self.state
                .touch_pos(view.path.to_string_lossy().to_string(), position);
            self.saved_page = position;
            self.save_due = Some(Instant::now() + Duration::from_millis(1000));
        }
    }

    /// 同一個資料夾裡的文字文件（依目前排序）
    fn sibling_documents(&self, path: &Path) -> Vec<PathBuf> {
        let mut entries: Vec<FileEntry> = path
            .parent()
            .map(scan_dir)
            .unwrap_or_default()
            .into_iter()
            .filter(|e| e.kind == EntryKind::Document)
            .collect();
        sort_entries(&mut entries, self.sort);
        entries.into_iter().map(|e| e.path).collect()
    }

    fn switch_document(&mut self, forward: bool) {
        let Some(current) = self.document.as_ref().map(|d| d.path.clone()) else {
            return;
        };
        let list = self.sibling_documents(&current);
        let target = list.iter().position(|p| p == &current).and_then(|i| {
            if forward {
                list.get(i + 1)
            } else {
                i.checked_sub(1).and_then(|i| list.get(i))
            }
        });
        match target {
            Some(path) => self.start_open_document(path.clone(), None),
            None => {
                let message = if forward {
                    "已經是最後一個，沒有下一個檔案 / 資料夾了"
                } else {
                    "已經是第一個，沒有上一個檔案 / 資料夾了"
                };
                self.notice = Some((message.to_string(), Instant::now()));
            }
        }
    }

    fn document_zoom(&self) -> u32 {
        self.state.document_zoom.unwrap_or(100)
    }

    fn set_document_zoom(&mut self, zoom: u32) {
        let zoom = zoom.clamp(document_view::ZOOM_MIN, document_view::ZOOM_MAX);
        if zoom != self.document_zoom() {
            self.state.document_zoom = Some(zoom);
            self.save_due = Some(Instant::now() + Duration::from_millis(1000));
        }
    }

    /// 閱讀時刪除目前的文字文件：成功後開下一份，已是最後一份就回到預覽模式
    fn delete_document_while_reading(&mut self, request: DeleteRequest) {
        let Some(path) = request.paths.first().cloned() else {
            return;
        };
        let list = self.sibling_documents(&path);
        let next = list
            .iter()
            .position(|p| p == &path)
            .and_then(|i| list.get(i + 1))
            .cloned();
        if let Err(error) = move_to_recycle_bin(&path) {
            self.status = format!("無法刪除：{error}");
            return;
        }
        self.document = None;
        self.close_book();
        let deleted_index = self.entries.iter().position(|e| e.path == path);
        self.forget_deleted_entry(&path);
        self.reload_after_file_op(None, deleted_index);
        if let Some(next) = next {
            self.start_open_document(next, None);
        }
        self.notice = Some((
            format!("{MOVED_TO_BIN_PREFIX}{}", request.name),
            Instant::now(),
        ));
    }

    fn open_video(&mut self, path: PathBuf) {
        if let Some(parent) = path.parent() {
            if self.folder_media.is_empty() || self.book_path.as_deref() != Some(parent) {
                self.folder_media = scan_dir(parent)
                    .into_iter()
                    .filter(|entry| matches!(entry.kind, EntryKind::Image | EntryKind::Video))
                    .collect();
                sort_entries(&mut self.folder_media, self.sort);
            }
            self.folder_media_pos = self
                .folder_media
                .iter()
                .position(|entry| entry.path == path);
        }
        self.close_book();
        if let Err(error) = ffmpeg::init() {
            self.status = format!("無法開啟影片：{error}");
            return;
        }
        let path_text = path.to_string_lossy().into_owned();
        // [video-safety] 解碼器初始化時內部出錯也不要讓整個程式閃退
        let created = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            egui_video::Player::new(&self.egui_ctx, &path_text)
        }));
        let created = match created {
            Ok(result) => result,
            Err(_) => {
                self.status = "無法開啟影片：解碼器發生內部錯誤".to_string();
                self.book_path = None;
                return;
            }
        };
        match created {
            Ok(mut player) => {
                if let Some(audio) = self.audio_device.as_mut() {
                    if let Err(error) = player.add_audio(audio) {
                        eprintln!(
                            "[audio] stream/decoder/resampler initialization failed: {error:#}"
                        );
                        self.status = format!("影片已開啟，但音訊裝置初始化失敗：{error}");
                    }
                } else {
                    self.status = "影片已開啟，但音訊裝置初始化失敗".to_string();
                }
                player.options.looping = false;
                // 沿用上次調整的音量（預設 50%），不會因為換影片而重設
                player.options.set_audio_volume(self.video_volume);
                player.start();
                self.video_player = Some(player);
                self.book_path = Some(path);
                self.page = 0;
                self.saved_page = usize::MAX;
                self.last_view.clear();
                self.video_seek_repeat = None;
                self.video_seek_hold_target = None;
            }
            Err(error) => {
                self.status = format!("無法開啟影片：{error}");
                self.book_path = None;
            }
        }
    }

    /// 以目前位置為基準跳 `delta_ms`。
    /// `approximate` 為 true 時只跳到最近的關鍵幀（很快，用在按住方向鍵快速倒退），
    /// 並記下真正的目標；放開按鍵後由 `finish_video_hold_seek` 精準對位。
    fn seek_video_by(&mut self, delta_ms: i64, approximate: bool) {
        // 近似 seek 之後，播放器顯示的位置是關鍵幀的時間，所以要以「真正的目標」為基準繼續累加
        let hold = self.video_seek_hold_target;
        if let Some(player) = self.video_player.as_mut() {
            if player.duration_ms > 0 {
                let base = hold.unwrap_or_else(|| player.elapsed_ms());
                let target = (base + delta_ms).clamp(0, player.duration_ms);
                let fraction = target as f32 / player.duration_ms as f32;
                if approximate {
                    player.seek_approx(fraction);
                    self.video_seek_hold_target = Some(target);
                } else {
                    player.seek(fraction);
                    self.video_seek_hold_target = None;
                }
            }
        }
    }

    /// 放開方向鍵：如果剛才是用近似 seek 快速倒退，這裡精準跳到真正的目標
    fn finish_video_hold_seek(&mut self) {
        if let Some(target) = self.video_seek_hold_target.take() {
            if let Some(player) = self.video_player.as_mut() {
                if player.duration_ms > 0 {
                    player.seek(target as f32 / player.duration_ms as f32);
                }
            }
        }
    }

    fn adjust_video_volume(&mut self, delta: f32) {
        if let Some(player) = self.video_player.as_mut() {
            let current = player.options.audio_volume.get();
            player.options.set_audio_volume(current + delta);
        }
    }

    fn toggle_video_playback(&mut self) {
        if let Some(player) = self.video_player.as_mut() {
            if player.player_state.get() == egui_video::PlayerState::Playing {
                player.pause();
            } else {
                player.resume();
            }
        }
    }

    fn switch_video(&mut self, forward: bool) {
        if let Some(pos) = self.folder_media_pos {
            let target_pos = if forward {
                pos.checked_add(1).filter(|i| *i < self.folder_media.len())
            } else {
                pos.checked_sub(1)
            };
            if let Some(target_pos) = target_pos {
                let target = self.folder_media[target_pos].clone();
                self.folder_media_pos = Some(target_pos);
                if target.kind == EntryKind::Video {
                    self.open_video(target.path);
                } else if let Some(dir) = target.path.parent() {
                    self.close_book();
                    match Book::open(dir, self.sort) {
                        Ok((book, effective, _)) => {
                            let image_index = match &book {
                                Book::Folder { files } => {
                                    files.iter().position(|p| p == &target.path)
                                }
                                _ => None,
                            }
                            .unwrap_or(0);
                            self.install_book(book, effective, Some(image_index));
                        }
                        Err(error) => self.status = error,
                    }
                }
                return;
            }
        }
        let Some(current) = self.book_path.clone() else {
            return;
        };
        let Some(parent) = current.parent() else {
            return;
        };
        let mut videos: Vec<FileEntry> = scan_dir(parent)
            .into_iter()
            .filter(|entry| entry.kind == EntryKind::Video)
            .collect();
        sort_entries(&mut videos, self.sort);
        let Some(index) = videos.iter().position(|entry| entry.path == current) else {
            return;
        };
        let target = if forward {
            videos.get(index + 1)
        } else {
            index.checked_sub(1).and_then(|i| videos.get(i))
        };
        if let Some(target) = target {
            self.open_video(target.path.clone());
        } else {
            self.notice = Some((
                if forward {
                    "已經是最後一部影片"
                } else {
                    "已經是第一部影片"
                }
                .to_string(),
                Instant::now(),
            ));
        }
    }

    fn cache_usage_bytes(&self) -> u64 {
        let pages = self
            .cache
            .values()
            .map(|slot| match slot {
                Slot::Ready(image) => image
                    .frames
                    .iter()
                    .map(|(texture, _)| texture.bytes() as u64)
                    .sum::<u64>(),
                _ => 0,
            })
            .sum::<u64>();
        let thumbs = self
            .thumbs
            .values()
            .map(|thumb| match thumb {
                Thumb::Ready(texture) => {
                    let size = texture.size();
                    size[0] as u64 * size[1] as u64 * 4
                }
                _ => 0,
            })
            .sum::<u64>();
        pages.saturating_add(thumbs)
    }

    // ── 瀏覽 ──

    fn set_browse_dir(&mut self, dir: PathBuf) {
        if self.browse_dir.as_ref() == Some(&dir) {
            return;
        }
        self.thumb_gen.fetch_add(1, SeqCst);
        self.job_queue.clear();
        self.thumbs.clear();
        self.select_single(None);
        self.pending_select = None;
        self.list_seen = usize::MAX;
        // 掃描放到背景執行緒；只等一小段時間，等不到就先顯示「正在讀取」，完成後由 poll_browse_scan 接手
        let (tx, rx) = mpsc::channel();
        let scan_target = dir.clone();
        let sort = self.sort;
        let ctx = self.egui_ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("browse-scan".to_string())
            .spawn(move || {
                let entries = std::panic::catch_unwind(|| {
                    let mut entries = scan_dir(&scan_target);
                    sort_entries(&mut entries, sort);
                    entries
                })
                .unwrap_or_default();
                if tx.send(entries).is_ok() {
                    ctx.request_repaint();
                }
            });
        self.browse_scan = None;
        self.entries = match spawned {
            Ok(_) => match rx.recv_timeout(BROWSE_SCAN_SYNC_WAIT) {
                Ok(entries) => entries,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    self.browse_scan = Some(rx);
                    Vec::new()
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => Vec::new(),
            },
            // 無法建立執行緒（極少見）：退回同步掃描
            Err(_) => {
                let mut entries = scan_dir(&dir);
                sort_entries(&mut entries, self.sort);
                entries
            }
        };
        self.state.last_dir = Some(dir.to_string_lossy().to_string());
        self.state.save();
        self.browse_dir = Some(dir);
    }

    /// 背景掃描的資料夾完成了：換上清單，並套用等待中的選取
    fn poll_browse_scan(&mut self) {
        let Some(rx) = self.browse_scan.as_ref() else {
            return;
        };
        let entries = match rx.try_recv() {
            Ok(entries) => entries,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Vec::new(),
        };
        self.browse_scan = None;
        self.entries = entries;
        // 掃描期間使用者可能改了排序
        sort_entries(&mut self.entries, self.sort);
        self.list_seen = usize::MAX;
        if let Some(select) = self.pending_select.take() {
            self.apply_select(select);
        }
    }

    fn apply_select(&mut self, select: PendingSelect) {
        let found = select.name.as_ref().and_then(|name| {
            self.entries.iter().position(|e| {
                &e.name == name && (!select.folder_only || e.kind == EntryKind::Folder)
            })
        });
        let target = found.or_else(|| {
            select
                .fallback_index
                .filter(|_| !self.entries.is_empty())
                .map(|i| i.min(self.entries.len() - 1))
        });
        self.select_single(target);
        if target.is_some() {
            self.scroll_to_selected = true;
        }
    }

    /// 只選取一個項目（或全部取消），並把它當成 Shift 範圍選取的起點
    fn select_single(&mut self, index: Option<usize>) {
        self.selected_thumb = index;
        self.select_anchor = index;
        self.selection.clear();
        self.selection.extend(index);
        self.rubber_band = None;
    }

    /// 選取 `anchor` 到 `to` 之間（含兩端）的所有項目；游標移到 `to`，起點不變
    fn select_range(&mut self, anchor: usize, to: usize) {
        self.selection.clear();
        self.selection.extend(anchor.min(to)..=anchor.max(to));
        self.selected_thumb = Some(to);
        self.select_anchor = Some(anchor);
    }

    /// Ctrl+點選：切換這一個項目的選取狀態，其他已選取的保留
    fn toggle_selected(&mut self, index: usize) {
        if !self.selection.remove(&index) {
            self.selection.insert(index);
        }
        self.selected_thumb = Some(index);
        self.select_anchor = Some(index);
    }

    /// 預覽模式目前選取的路徑（依清單順序）
    fn selected_paths(&self) -> Vec<PathBuf> {
        self.selection
            .iter()
            .filter_map(|&i| self.entries.get(i))
            .map(|e| e.path.clone())
            .collect()
    }

    /// 右鍵選單要處理的項目：點在已選取的項目上就是整組選取，否則只有點到的那一個
    fn menu_targets(&self, index: usize) -> Vec<PathBuf> {
        if self.selection.contains(&index) && self.selection.len() > 1 {
            self.selected_paths()
        } else {
            self.entries
                .get(index)
                .map(|e| vec![e.path.clone()])
                .unwrap_or_default()
        }
    }

    /// 資料夾已經掃完就立刻選取；還在背景掃描就等掃完再選
    fn select_after_scan(&mut self, select: PendingSelect) {
        if self.browse_scan.is_some() {
            self.pending_select = Some(select);
        } else {
            self.apply_select(select);
        }
    }

    fn refresh(&mut self) {
        if let Some(d) = self.browse_dir.take() {
            self.set_browse_dir(d);
        }
    }

    fn close_book(&mut self) {
        self.stop_playback();
        self.persist_document();
        self.document = None;
        // [video-safety] 內部出過錯的播放器，停止與釋放時也可能再出錯，所以都包起來
        if let Some(player) = self.video_player.as_mut() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| player.stop()));
        }
        let old_player = self.video_player.take();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || drop(old_player)));
        self.video_seek_repeat = None;
        self.video_seek_hold_target = None;
        // 回到縮圖時，讓剛剛看的那個檔案維持選取
        let cur_name = match (&self.book, &self.book_path) {
            (Some(Book::Folder { files }), _) => files
                .get(self.page)
                .and_then(|f| f.file_name())
                .map(|n| n.to_string_lossy().to_string()),
            (Some(_), Some(p)) | (None, Some(p)) => {
                p.file_name().map(|n| n.to_string_lossy().to_string())
            }
            _ => None,
        };
        if let Some(name) = cur_name {
            if let Some(i) = self.entries.iter().position(|e| e.name == name) {
                self.select_single(Some(i));
            }
        }
        self.book = None;
        self.book_path = None;
        self.list_seen = usize::MAX;
        self.loading = None;
        self.reset_pages();
        self.last_view.clear();
        self.status.clear();
        self.saved_page = usize::MAX;
    }

    fn browse_to(&mut self, dir: PathBuf) {
        self.close_book();
        self.set_browse_dir(dir);
    }

    /// 回到上一層資料夾的縮圖，並選取剛剛離開的那個資料夾
    fn go_up_dir(&mut self) {
        let Some(cur) = self.browse_dir.clone() else {
            return;
        };
        let parent = match cur.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => return, // 已經是最上層（磁碟根目錄）
        };
        let name = cur.file_name().map(|n| n.to_string_lossy().to_string());
        self.browse_to(parent);
        if name.is_some() {
            self.select_after_scan(PendingSelect {
                name,
                folder_only: true,
                fallback_index: None,
            });
        }
    }

    /// 從檔案清單 / 縮圖開啟檔案
    fn open_entry(&mut self, path: PathBuf) {
        // 資料夾：進去瀏覽，不是當成一本書直接開
        if path.is_dir() {
            self.browse_to(path);
            return;
        }

        // 同一個資料夾裡切換圖片：只換頁，不用重新讀取
        if let (Some(Book::Folder { files }), Some(bp)) = (&self.book, &self.book_path) {
            if path.parent() == Some(bp.as_path()) {
                if let Some(pos) = files.iter().position(|f| f == &path) {
                    self.page = pos;
                    return;
                }
            }
        }
        self.open_path(path);
    }

    fn apply_sort(&mut self) {
        // 排序可能改變目前頁面索引，讓自動播放重新以新順序完整計時。
        self.playback_due = None;
        self.playback_key = None;
        sort_entries(&mut self.entries, self.sort);
        self.select_single(None);
        // 開著資料夾時，頁面順序跟著排序走，並停留在原本那張
        if let (Some(Book::Folder { files }), Some(dir)) =
            (self.book.as_mut(), self.book_path.clone())
        {
            let cur = files.get(self.page).cloned();
            if let Ok(new_files) = list_images(&dir, self.sort) {
                let pos = cur
                    .and_then(|c| new_files.iter().position(|f| f == &c))
                    .unwrap_or(0);
                *files = new_files;
                self.folder_media = scan_dir(&dir)
                    .into_iter()
                    .filter(|entry| matches!(entry.kind, EntryKind::Image | EntryKind::Video))
                    .collect();
                sort_entries(&mut self.folder_media, self.sort);
                self.page = pos;
                self.reset_pages();
            }
        }
    }

    // ── 開啟 ──

    fn open_path(&mut self, path: PathBuf) {
        self.nav_start = None;
        self.open_path_inner(path);
    }

    fn open_path_inner(&mut self, path: PathBuf) {
        // 要在壓縮檔之前判斷：DOCX 與 ODT 的檔頭就是 ZIP
        if path_has_document_ext(&path) && !path.is_dir() {
            self.start_open_document(path, None);
            return;
        }
        if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| VIDEO_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        {
            self.open_video(path);
            return;
        }
        if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        {
            self.start_open_pdf(path);
            return;
        }
        // RAR / 7z：在背景執行緒解壓縮，視窗才不會卡住
        if let Some(kind) = detect_archive(&path) {
            if kind != ArcKind::Zip {
                self.start_extract(path, kind);
                return;
            }
        }
        self.loading = None;
        match Book::open(&path, self.sort) {
            Ok((book, effective, start)) => self.install_book(book, effective, start),
            Err(e) => {
                self.nav_start = None;
                self.status = e;
            }
        }
    }

    fn start_extract(&mut self, path: PathBuf, kind: ArcKind) {
        let (tx, rx) = mpsc::channel();
        let worker_path = path.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                extract_archive(&worker_path, kind, Some(&tx), Some(&*worker_cancel))
            }))
            .unwrap_or_else(|_| Err("解壓縮時發生內部錯誤（檔案可能已損毀）".to_string()))
            .map(|book| (book, worker_path.clone()));
            // 如果使用者已經改開別的檔案，接收端已關閉，
            // 這裡送不出去的 Book 會被丟棄並自動清掉暫存檔
            let _ = tx.send(LoadMsg::Done(result));
        });
        self.loading = Some(Loading {
            rx,
            path,
            count: 0,
            cancel,
            finished: false,
        });
        self.status.clear();
    }

    fn start_open_pdf(&mut self, path: PathBuf) {
        // Replacing Loading cancels the previous UI request without blocking its
        // non-cancellable parser worker.
        self.loading = None;
        #[cfg(debug_assertions)]
        let cache_lookup_started = Instant::now();
        let key = match pdf_cache_key(&path) {
            Ok(key) => key,
            Err(error) => {
                self.nav_start = None;
                self.status = format!("無法檢查 PDF 檔案：{error}");
                return;
            }
        };
        if let Some((pdf, page_count)) = self.pdf_cache.get(&key) {
            pdf_debug!(
                "PDF_CACHE_HIT file={} lookup_elapsed_ms={} skipped_Book::open=true",
                pdf_file_name(&path),
                cache_lookup_started.elapsed().as_millis()
            );
            self.install_book(Book::Pdf { pdf, page_count }, path, None);
            return;
        }
        pdf_debug!(
            "PDF_CACHE_MISS file={} lookup_elapsed_ms={}",
            pdf_file_name(&path),
            cache_lookup_started.elapsed().as_millis()
        );

        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let request = PdfLoadRequest {
            path: path.clone(),
            key,
            cancel: cancel.clone(),
            tx,
        };
        if !self.pdf_loader.submit(request) {
            self.nav_start = None;
            self.status = "PDF 背景載入佇列無法使用".to_string();
            return;
        }
        self.loading = Some(Loading {
            rx,
            path,
            count: 0,
            cancel,
            finished: false,
        });
        self.status.clear();
    }

    fn install_book(&mut self, book: Book, effective: PathBuf, start: Option<usize>) {
        let len = book.len();
        let skipped_entries = match &book {
            Book::Zip {
                skipped_entries, ..
            } => *skipped_entries,
            _ => 0,
        };
        let key = effective.to_string_lossy().to_string();
        let page = match self.nav_start.take() {
            Some(NavStart::First) => 0,
            None => start
                .or_else(|| self.state.pos.get(&key).map(|(page, _)| *page))
                .unwrap_or(0)
                .min(len.saturating_sub(1)),
        };
        let dir = if effective.is_dir() {
            effective.clone()
        } else {
            effective
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| PathBuf::from("."))
        };
        self.reset_pages();
        self.folder_media.clear();
        self.folder_media_pos = None;
        if let Some(Book::Folder { .. }) = Some(&book) {
            self.folder_media = scan_dir(&effective)
                .into_iter()
                .filter(|entry| matches!(entry.kind, EntryKind::Image | EntryKind::Video))
                .collect();
            sort_entries(&mut self.folder_media, self.sort);
        }
        self.persist_document();
        self.document = None;
        self.book = Some(book);
        self.book_path = Some(effective);
        self.page = page;
        self.anim_page = usize::MAX;
        self.anim_started = false;
        self.anim_start = Instant::now();
        self.playback_due = None;
        self.playback_key = None;
        self.saved_page = usize::MAX; // 強制存一次
        self.status.clear();
        self.notice = (skipped_entries > 0).then(|| {
            (
                format!(
                    "{}: {}",
                    tr(self.state.language, "已略過無法讀取的壓縮檔項目"),
                    skipped_entries
                ),
                Instant::now(),
            )
        });
        self.list_seen = usize::MAX;
        self.set_browse_dir(dir);
    }

    fn request_delete(&mut self, paths: Vec<PathBuf>, from_reading: bool) {
        if paths.is_empty() {
            return;
        }
        let name = items_name(&paths);
        self.pending_delete = Some(DeleteRequest {
            paths,
            name,
            from_reading,
        });
    }

    /// 閱讀模式按 Delete：只處理「獨立的圖片」（資料夾裡的單張圖片）與「影片」；
    /// 壓縮檔與 PDF 裡的頁面不是獨立檔案，不處理。
    fn request_reading_delete(&mut self) {
        let path = if self.video_player.is_some() || self.document.is_some() {
            self.book_path.clone()
        } else {
            self.folder_file_at(self.page)
        };
        if let Some(path) = path {
            self.request_delete(vec![path], true);
        }
    }

    /// 刪除確認視窗
    fn delete_dialog_ui(&mut self, ctx: &egui::Context) {
        let Some(request) = self.pending_delete.as_ref() else {
            return;
        };
        let language = self.state.language;
        let name = if request.paths.len() > 1 {
            item_count_text(language, request.paths.len())
        } else {
            display_name(&request.name)
        };
        // 多個項目時列出前幾個檔名，讓使用者確認選到的是哪些
        let preview: Vec<String> = if request.paths.len() > 1 {
            request
                .paths
                .iter()
                .take(DELETE_PREVIEW_NAMES)
                .map(|p| {
                    display_name(
                        &p.file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default(),
                    )
                })
                .collect()
        } else {
            Vec::new()
        };
        let more = request.paths.len() > DELETE_PREVIEW_NAMES;
        let mut decision: Option<bool> = None;
        egui::Window::new(tr(language, "刪除確認"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_max_width(380.0);
                let prompt = if cfg!(target_os = "macos") {
                    "要把下列項目移到垃圾桶嗎？"
                } else {
                    "要把下列項目移到資源回收桶嗎？"
                };
                ui.label(tr(language, prompt));
                ui.add_space(6.0);
                ui.label(egui::RichText::new(name).strong());
                for file in &preview {
                    ui.label(file);
                }
                if more {
                    ui.label("…");
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button(tr(language, "刪除")).clicked() {
                        decision = Some(true);
                    }
                    if ui.button(tr(language, "取消")).clicked() {
                        decision = Some(false);
                    }
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            decision = Some(false);
        }
        // Enter 確認刪除；但如果使用者用 Tab 把焦點移到某個按鈕上，Enter 就交給那個按鈕處理
        if decision.is_none()
            && ctx.input(|i| i.key_pressed(egui::Key::Enter))
            && ctx.memory(|m| m.focused().is_none())
        {
            decision = Some(true);
        }
        match decision {
            Some(true) => self.confirm_delete(),
            Some(false) => self.pending_delete = None,
            None => {}
        }
    }

    fn confirm_delete(&mut self) {
        let Some(request) = self.pending_delete.take() else {
            return;
        };
        if request.from_reading {
            self.delete_while_reading(request);
            return;
        }
        // 逐一移到資源回收桶；某一個失敗（例如被別的程式占用）時其他的照常處理
        let mut first_index: Option<usize> = None;
        let mut deleted = 0usize;
        let mut first_error: Option<String> = None;
        for path in &request.paths {
            match move_to_recycle_bin(path) {
                Ok(()) => {
                    let index = self.entries.iter().position(|e| &e.path == path);
                    first_index = match (first_index, index) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (a, b) => a.or(b),
                    };
                    self.forget_deleted_entry(path);
                    deleted += 1;
                }
                Err(error) => {
                    if first_error.is_none() {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default();
                        first_error = Some(if request.paths.len() > 1 {
                            format!("{name}：{}", localize_message(self.state.language, &error))
                        } else {
                            error
                        });
                    }
                }
            }
        }
        if deleted > 0 {
            self.reload_after_file_op(None, first_index);
            let detail = if request.paths.len() > 1 {
                items_count_message(deleted)
            } else {
                request.name.clone()
            };
            self.notice = Some((format!("{MOVED_TO_BIN_PREFIX}{detail}"), Instant::now()));
        }
        if let Some(error) = first_error {
            self.status = format!("無法刪除：{error}");
        }
    }

    /// 檔案已經刪掉了：把它從縮圖清單與選取狀態裡拿掉
    /// 清掉樹狀資料夾清單的快取，讓新增或刪除的資料夾下次展開時重新讀取
    fn invalidate_tree_cache(&mut self) {
        for root in &mut self.tree_roots {
            root.children = None;
            root.loading = None;
        }
    }

    /// 檔案操作（刪除、貼上）之後：重新讀取目前資料夾與樹狀清單，並選取適當的項目。
    /// 優先選取名稱是 `select_name` 的項目；找不到就選取 `fallback_index` 附近的項目。
    fn reload_after_file_op(&mut self, select_name: Option<String>, fallback_index: Option<usize>) {
        self.invalidate_tree_cache();
        self.refresh();
        self.select_after_scan(PendingSelect {
            name: select_name,
            folder_only: false,
            fallback_index,
        });
    }

    fn forget_deleted_entry(&mut self, path: &Path) {
        self.thumbs.remove(path);
        if let Some(index) = self.entries.iter().position(|e| e.path == path) {
            self.entries.remove(index);
            // 刪掉的項目之後的索引都往前移一格
            let shift = |i: usize| if i > index { i - 1 } else { i };
            self.selection = self
                .selection
                .iter()
                .filter(|&&i| i != index)
                .map(|&i| shift(i))
                .collect();
            self.select_anchor = self.select_anchor.filter(|&i| i != index).map(shift);
            self.selected_thumb = match self.selected_thumb {
                Some(selected) if selected == index => {
                    if self.entries.is_empty() {
                        None
                    } else {
                        Some(index.min(self.entries.len() - 1))
                    }
                }
                Some(selected) => Some(shift(selected)),
                None => None,
            };
            if self.selection.is_empty() {
                self.selection.extend(self.selected_thumb);
            }
            self.list_seen = usize::MAX;
        }
    }

    /// 閱讀模式刪除目前的圖片或影片。
    /// 成功：自動切到下一項；已是最後一項就回到預覽模式。失敗：留在原本的畫面。
    fn delete_while_reading(&mut self, request: DeleteRequest) {
        if self.document.is_some() {
            self.delete_document_while_reading(request);
            return;
        }
        let Some(path) = request.paths.first().cloned() else {
            return;
        };
        let is_video = self.video_player.is_some();

        // 先算出「下一項」（刪完要切過去的目標）：同資料夾的圖片與影片，依目前排序
        let parent = path.parent().map(Path::to_path_buf);
        let mut media: Vec<FileEntry> = parent
            .as_deref()
            .map(scan_dir)
            .unwrap_or_default()
            .into_iter()
            .filter(|e| matches!(e.kind, EntryKind::Image | EntryKind::Video))
            .collect();
        sort_entries(&mut media, self.sort);
        let next: Option<FileEntry> = media
            .iter()
            .position(|e| e.path == path)
            .and_then(|p| media.get(p + 1))
            .cloned();
        media.retain(|e| e.path != path);

        // 影片播放中檔案是被占用的，Windows 不允許刪除，所以先關掉播放器
        let resume_ms = self.video_player.as_ref().map(|p| p.elapsed_ms());
        if is_video {
            self.close_book();
        }

        match move_to_recycle_bin(&path) {
            Err(error) => {
                let message = format!("無法刪除：{error}");
                if is_video {
                    // 刪除失敗：把影片重新打開，並回到剛剛的位置
                    self.open_video(path.clone());
                    if let (Some(ms), Some(player)) = (resume_ms, self.video_player.as_mut()) {
                        if player.duration_ms > 0 {
                            player.seek(ms as f32 / player.duration_ms as f32);
                        }
                    }
                }
                self.status = message;
            }
            Ok(()) => {
                let deleted_index = self.entries.iter().position(|e| e.path == path);
                self.forget_deleted_entry(&path);
                self.folder_media = media;
                self.folder_media_pos = None;
                match next {
                    None => {
                        // 已是最後一項：返回預覽模式（影片在刪除前就已經關閉）
                        if !is_video {
                            self.close_book();
                        }
                    }
                    Some(entry) if entry.kind == EntryKind::Video => {
                        self.folder_media_pos =
                            self.folder_media.iter().position(|e| e.path == entry.path);
                        self.open_video(entry.path);
                    }
                    Some(entry) => {
                        // 圖片：重新讀取資料夾（不再包含剛刪掉的檔案），並跳到下一張
                        self.close_book();
                        if let Some(dir) = entry.path.parent().map(Path::to_path_buf) {
                            match Book::open(&dir, self.sort) {
                                Ok((book, effective, _)) => {
                                    let index = match &book {
                                        Book::Folder { files } => {
                                            files.iter().position(|p| p == &entry.path)
                                        }
                                        _ => None,
                                    }
                                    .unwrap_or(0);
                                    self.install_book(book, effective, Some(index));
                                }
                                Err(error) => self.status = error,
                            }
                        }
                    }
                }
                self.reload_after_file_op(None, deleted_index);
                self.notice = Some((
                    format!("{MOVED_TO_BIN_PREFIX}{}", request.name),
                    Instant::now(),
                ));
            }
        }
    }

    /// 貼上事件帶來的剪貼簿文字，是不是我們剛剛「剪下／複製」時放進去的那一份
    fn clipboard_matches(&self, text: &str) -> bool {
        self.file_clipboard
            .as_ref()
            .is_some_and(|(paths, _)| clipboard_text(paths) == text.replace('\r', "").trim())
    }

    fn clip_paths(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>, mode: ClipMode) {
        if paths.is_empty() {
            return;
        }
        // 同時把路徑文字放進系統剪貼簿：egui 只有在剪貼簿裡有文字時才會送出 Ctrl／Cmd+V 的貼上事件，
        // 之後貼上時再比對這段文字，確認剪貼簿還沒有被別的東西取代
        ctx.copy_text(clipboard_text(&paths));
        let name = items_name(&paths);
        let message = match mode {
            ClipMode::Copy => format!("已複製：{name}"),
            ClipMode::Cut => format!("已剪下：{name}"),
        };
        self.file_clipboard = Some((paths, mode));
        self.notice = Some((message, Instant::now()));
    }

    /// 把「剪下／複製」的項目貼到目前瀏覽的資料夾
    fn paste_clipboard(&mut self) {
        let Some((sources, mode)) = self.file_clipboard.clone() else {
            return;
        };
        let Some(dir) = self.browse_dir.clone() else {
            return;
        };
        let mut pasted: Vec<String> = Vec::new();
        // 剪下時，已經搬走（或貼回原處而不需要動）的項目要從剪貼簿拿掉，其餘的留著可以再試
        let mut remaining: Vec<PathBuf> = Vec::new();
        let mut first_error: Option<String> = None;
        for source in &sources {
            match paste_one(source, mode, &dir) {
                Ok(Some(destination)) => pasted.push(
                    destination
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default(),
                ),
                Ok(None) => {}
                Err(error) => {
                    if std::fs::symlink_metadata(source).is_ok() {
                        remaining.push(source.clone());
                    }
                    if first_error.is_none() {
                        first_error = Some(if sources.len() > 1 {
                            let name = source
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_default();
                            format!("{name}：{}", localize_message(self.state.language, &error))
                        } else {
                            error
                        });
                    }
                }
            }
        }
        if mode == ClipMode::Cut {
            self.file_clipboard = (!remaining.is_empty()).then_some((remaining, mode));
        } else if sources
            .iter()
            .all(|s| std::fs::symlink_metadata(s).is_err())
        {
            self.file_clipboard = None;
        }
        if let Some(last) = pasted.last().cloned() {
            // 貼上的項目就在目前資料夾裡：重新讀取資料夾（同一個資料夾不會被 set_browse_dir 重讀），
            // 並選取最後貼上的項目
            self.reload_after_file_op(Some(last.clone()), None);
            let detail = if pasted.len() > 1 {
                items_count_message(pasted.len())
            } else {
                last
            };
            self.notice = Some((format!("已貼上：{detail}"), Instant::now()));
        }
        if let Some(error) = first_error {
            self.status = format!("無法貼上：{error}");
        }
    }

    fn poll_drive_roots(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.drive_roots_rx.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok(drives) => {
                self.tree_roots.extend(drives);
                self.drive_roots_rx = None;
                ctx.request_repaint();
            }
            Err(mpsc::TryRecvError::Empty) => {
                // 還在偵測中：過一會兒再看
                ctx.request_repaint_after(Duration::from_millis(200));
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.drive_roots_rx = None;
            }
        }
    }

    fn poll_loading(&mut self, ctx: &egui::Context) {
        let Some(l) = self.loading.as_mut() else {
            return;
        };
        let mut finished: Option<Result<(Book, PathBuf), String>> = None;
        let mut finished_document = None;
        loop {
            match l.rx.try_recv() {
                Ok(LoadMsg::Document(result, forced)) => {
                    finished_document = Some((result, forced));
                    break;
                }
                Ok(LoadMsg::Progress(n)) => l.count = n,
                Ok(LoadMsg::Done(r)) => finished = Some(r),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    // 背景執行緒已經結束卻沒有回報結果：不要一直卡在「解壓縮中」
                    if finished.is_none() {
                        finished = Some(Err("解壓縮程序意外中止".to_string()));
                    }
                    break;
                }
            }
        }
        if let Some((result, forced)) = finished_document {
            l.finished = true;
            let path = l.path.clone();
            self.loading = None;
            match result {
                Ok(doc) => self.install_document(*doc, path, forced),
                Err(error) => self.status = error,
            }
            return;
        }
        match finished {
            Some(r) => {
                l.finished = true;
                self.loading = None;
                match r {
                    Ok((book, path)) => self.install_book(book, path, None),
                    Err(e) => {
                        self.nav_start = None;
                        self.status = e;
                    }
                }
            }
            None => ctx.request_repaint_after(Duration::from_millis(100)),
        }
    }

    fn poll_thumbs(&mut self, ctx: &egui::Context) {
        let cur = self.thumb_gen.load(SeqCst);
        let mut got = 0;
        loop {
            if got >= 8 {
                ctx.request_repaint(); // 還有的話，下一幀再處理
                break;
            }
            match self.res_rx.try_recv() {
                Ok(res) => {
                    got += 1;
                    if res.gen != cur {
                        continue;
                    }
                    let thumb = match res.image {
                        Some(img) => Thumb::Ready(ctx.load_texture(
                            format!("thumb:{}", res.path.display()),
                            img,
                            egui::TextureOptions::LINEAR,
                        )),
                        None => Thumb::Failed,
                    };
                    self.thumbs.insert(res.path, thumb);
                }
                Err(_) => break,
            }
        }
    }

    fn persist(&mut self) {
        let key = match &self.book_path {
            Some(p) => p.to_string_lossy().to_string(),
            None => return,
        };
        self.state.touch_pos(key, self.page);
        self.saved_page = self.page;
        // 停止翻頁約 1 秒後才真的寫檔（結束程式時會立刻寫）
        self.save_due = Some(Instant::now() + Duration::from_millis(1000));
    }

    fn remember_preferences(&mut self) {
        self.state.spread = Some(self.spread);
        self.state.rtl = Some(self.rtl);
        self.state.cover_alone = Some(self.cover_alone);
        self.state.fit = Some(self.fit);
        self.state.sort_key = Some(self.sort.key);
        self.state.sort_asc = Some(self.sort.asc);
    }

    // ── 閱讀 ──

    /// 這本書的頁面要套用的濾鏡。PDF 不套用（依顯示需要重新繪製的向量內容）。
    fn page_filter(&self) -> Option<FilterSettings> {
        let filter = self.state.filter;
        (filter.any_active() && !matches!(self.book, Some(Book::Pdf { .. }))).then_some(filter)
    }

    /// 目前顯示的內容是不是不套用濾鏡的類型（影片、PDF、動畫），是的話濾鏡面板鎖定不能調整
    fn filter_locked(&self) -> bool {
        if self.video_player.is_some()
            || self.document.is_some()
            || matches!(self.book, Some(Book::Pdf { .. }))
        {
            return true;
        }
        if self.book.is_none() {
            return false;
        }
        // 雙頁模式時，相鄰那一頁是動畫也算
        let pages = if self.spread {
            vec![self.page, self.page + 1]
        } else {
            vec![self.page]
        };
        pages.iter().any(
            |i| matches!(self.cache.get(i), Some(Slot::Ready(image)) if image.frames.len() > 1),
        )
    }

    /// 濾鏡設定改了：停手一小段時間後重新解碼目前的頁面並存檔（拖曳滑桿時不會每一幀都重解）
    fn apply_filter_change(&mut self, ctx: &egui::Context) {
        let Some(changed_at) = self.filter_changed_at else {
            return;
        };
        let wait = Duration::from_millis(250);
        if changed_at.elapsed() < wait {
            ctx.request_repaint_after(wait - changed_at.elapsed());
            return;
        }
        self.filter_changed_at = None;
        self.reset_pages();
        self.state.save();
        ctx.request_repaint();
    }

    /// 側邊欄的濾鏡面板（介面參考 MangaMeeya 的「調整尺寸濾鏡」）
    /// 設定整個介面的縮放並保存；`None` 表示回到 100%
    fn set_ui_zoom(&mut self, ctx: &egui::Context, zoom: Option<f32>) {
        let zoom = zoom.map_or(1.0, |z| {
            // 四捨五入到 10%，避免浮點誤差累積成 1.2000001 之類的值
            ((z * 10.0).round() / 10.0).clamp(UI_ZOOM_MIN, UI_ZOOM_MAX)
        });
        ctx.set_zoom_factor(zoom);
        self.state.ui_zoom = Some(zoom);
        self.state.save();
    }

    /// 「佈景主題 → 調整介面大小」子選單：拉桿與重設按鈕。
    /// 拖曳途中只改數字、放開才套用：介面一縮放，拉桿本身的位置跟著變，
    /// 邊拖邊套用會讓游標對到的數值一直跳動。
    fn ui_zoom_menu(&mut self, ui: &mut egui::Ui) {
        let lang = self.state.language;
        let ctx = ui.ctx().clone();
        let current = (ctx.zoom_factor() * 100.0).round() as u32;
        let mut percent = self.ui_zoom_pending.unwrap_or(current);
        let response = ui.add(
            egui::Slider::new(
                &mut percent,
                (UI_ZOOM_MIN * 100.0) as u32..=(UI_ZOOM_MAX * 100.0) as u32,
            )
            .step_by(10.0)
            .suffix("%"),
        );
        if response.dragged() {
            self.ui_zoom_pending = Some(percent);
        } else if response.changed() || response.drag_stopped() || self.ui_zoom_pending.is_some() {
            self.ui_zoom_pending = None;
            if percent != current {
                self.set_ui_zoom(&ctx, Some(percent as f32 / 100.0));
            }
        }
        // 縮小／重設／放大：重設放中間
        ui.horizontal(|ui| {
            if ui.button(tr(lang, "縮小")).clicked() {
                self.ui_zoom_pending = None;
                self.set_ui_zoom(&ctx, Some(ctx.zoom_factor() - UI_ZOOM_STEP));
            }
            if ui.button(tr(lang, "重設")).clicked() {
                self.ui_zoom_pending = None;
                self.set_ui_zoom(&ctx, None);
            }
            if ui.button(tr(lang, "放大")).clicked() {
                self.ui_zoom_pending = None;
                self.set_ui_zoom(&ctx, Some(ctx.zoom_factor() + UI_ZOOM_STEP));
            }
        });
    }

    /// Ctrl+Shift+加號（或等號）放大、Ctrl+Shift+減號縮小。英文鍵盤上 Shift+= 是「+」，
    /// 所以邏輯鍵與實體鍵都要接受。還原只放在選單，不設快速鍵（作者決定；
    /// Ctrl+Shift+0 在 Windows 常被輸入法註冊成系統快速鍵，程式收不到）。
    fn handle_ui_zoom_keys(&mut self, ctx: &egui::Context) {
        let mut step = 0i32;
        ctx.input(|i| {
            for event in &i.events {
                if let egui::Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                {
                    if !(modifiers.command && modifiers.shift) || modifiers.alt {
                        continue;
                    }
                    let is = |k: egui::Key| *key == k || *physical_key == Some(k);
                    if is(egui::Key::Plus) || is(egui::Key::Equals) {
                        step += 1;
                    } else if is(egui::Key::Minus) {
                        step -= 1;
                    }
                }
            }
        });
        if step != 0 {
            let zoom = ctx.zoom_factor() + step as f32 * UI_ZOOM_STEP;
            self.set_ui_zoom(ctx, Some(zoom));
        }
    }

    fn current_location(&self) -> Option<PathBuf> {
        self.tree_location.clone()
    }

    /// 閱讀中的書或瀏覽的資料夾改變時，重新計算樹狀資料夾要標示的位置，
    /// 並在「跟隨目前位置」開啟時展開到那裡。
    fn update_tree_follow(&mut self) {
        let key = (self.book_path.clone(), self.browse_dir.clone());
        if key == self.tree_follow_key {
            return;
        }
        self.tree_follow_key = key;
        let location = match &self.book_path {
            Some(p) if p.is_dir() => Some(p.clone()),
            Some(p) => p.parent().map(Path::to_path_buf),
            None => self.browse_dir.clone(),
        };
        if location == self.tree_location {
            return;
        }
        self.tree_location = location.clone();
        let from_tree_click = self.tree_clicked.take().is_some_and(|c| {
            location
                .as_deref()
                .is_some_and(|l| path_compare_parts(l) == path_compare_parts(&c))
        });
        if self.state.tree_follow.unwrap_or(true) && !from_tree_click {
            self.tree_reveal = location.map(|l| (l, Instant::now()));
        }
    }

    /// 右鍵選單用：目標裡（有沒有還不在我的最愛的，有沒有已經在的）
    fn favorite_flags(&self, targets: &[PathBuf]) -> (bool, bool) {
        let mut flags = (false, false);
        for t in targets {
            if self.state.favorites.iter().any(|f| same_path(f, t)) {
                flags.1 = true;
            } else {
                flags.0 = true;
            }
        }
        flags
    }

    fn add_favorites(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            if self.state.favorites.len() >= FAVORITES_LIMIT {
                break;
            }
            if !self.state.favorites.iter().any(|f| same_path(f, &path)) {
                self.state.favorites.push(path);
            }
        }
        self.favorites_kinds = None;
        self.state.save();
    }

    fn remove_favorites(&mut self, paths: &[PathBuf]) {
        self.state
            .favorites
            .retain(|f| !paths.iter().any(|p| same_path(f, p)));
        if self
            .favorites_focus
            .as_ref()
            .is_some_and(|f| paths.iter().any(|p| same_path(f, p)))
        {
            self.favorites_focus = None;
        }
        self.favorites_kinds = None;
        self.state.save();
    }

    /// 我的最愛面板。找不到的項目以灰字顯示但不自動移除（外接硬碟、網路磁碟可能只是暫時沒接上）。
    fn favorites_panel_ui(&mut self, ui: &mut egui::Ui, actions: &mut Vec<UiAction>) {
        let lang = self.state.language;
        let stale = self.favorites_kinds.as_ref().is_none_or(|(at, kinds)| {
            at.elapsed() > FAVORITES_REFRESH || kinds.len() != self.state.favorites.len()
        });
        if stale {
            let kinds = self
                .state
                .favorites
                .iter()
                .map(|p| path_entry_kind(p))
                .collect();
            self.favorites_kinds = Some((Instant::now(), kinds));
        }
        if self.state.favorites.is_empty() {
            ui.weak(tr(lang, "在檔案或資料夾上按右鍵即可加入"));
            return;
        }
        let current = self.book_path.clone().or_else(|| self.browse_dir.clone());
        let kinds = self
            .favorites_kinds
            .as_ref()
            .map(|(_, k)| k.clone())
            .unwrap_or_default();
        let mut new_focus = None;
        for (i, path) in self.state.favorites.iter().enumerate() {
            let kind = kinds.get(i).copied().flatten();
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                // 磁碟根目錄沒有檔名，直接顯示路徑
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            let name = display_name(&name);
            let is_current = current.as_deref().is_some_and(|c| same_path(c, path))
                || self
                    .favorites_focus
                    .as_deref()
                    .is_some_and(|f| same_path(f, path));
            ui.horizontal(|ui| {
                Self::file_type_icon(ui, kind.unwrap_or(EntryKind::Image));
                let text = if kind.is_some() {
                    egui::RichText::new(name)
                } else {
                    egui::RichText::new(name).weak().strikethrough()
                };
                let resp = ui.selectable_label(is_current, text);
                let resp = resp.on_hover_ui(|ui| {
                    ui.label(display_name(&path.to_string_lossy()));
                    if kind.is_none() {
                        ui.weak(tr(lang, "找不到這個項目"));
                    }
                });
                if resp.clicked() || resp.secondary_clicked() {
                    new_focus = Some(path.clone());
                }
                if resp.clicked() && kind.is_some() {
                    actions.push(UiAction::Open(path.clone()));
                }

                resp.context_menu(|ui| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    ui.set_min_width(96.0);
                    if ui
                        .add_enabled(kind.is_some(), egui::Button::new(tr(lang, "開啟")))
                        .clicked()
                    {
                        actions.push(UiAction::Open(path.clone()));
                        ui.close_menu();
                    }
                    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
                    if ui
                        .add_enabled(
                            parent.is_some_and(|p| p.is_dir()),
                            egui::Button::new(tr(lang, "開啟所在資料夾")),
                        )
                        .clicked()
                    {
                        if let Some(p) = parent {
                            actions.push(UiAction::Browse(p.to_path_buf()));
                        }
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button(tr(lang, "從我的最愛移除")).clicked() {
                        actions.push(UiAction::RemoveFavorites(vec![path.clone()]));
                        ui.close_menu();
                    }
                });
            });
        }
        if new_focus.is_some() {
            self.favorites_focus = new_focus;
        }
    }

    /// 「圖片資訊」視窗的內容，每一段是一個項目：閱讀時是畫面上顯示的每一頁（雙頁並排時兩頁，
    /// 依閱讀順序），播放影片時是影片，瀏覽時是選取的項目
    fn image_info_sections(&mut self, ctx: &egui::Context) -> Vec<Vec<(&'static str, String)>> {
        let location = |p: &Path| display_name(&p.to_string_lossy());
        if self.book.is_some() {
            let pages = self.visible_pages(ctx);
            let Some(book) = &self.book else {
                return Vec::new();
            };
            let len = book.len();
            let mut sections = Vec::new();
            for (n, &i) in pages.iter().enumerate() {
                let mut rows: Vec<(&'static str, String)> = Vec::new();
                rows.push(("名稱", display_name(&book.name(i))));
                // 同一本書的頁面位置都一樣，只在第一段顯示
                if n == 0 {
                    if let Some(p) = &self.book_path {
                        rows.push(("位置", location(p)));
                    }
                }
                rows.push(("頁碼", format!("{} / {len}", i + 1)));
                self.page_info_rows(i, &mut rows);
                sections.push(rows);
            }
            return sections;
        }
        let mut rows: Vec<(&'static str, String)> = Vec::new();
        if let (Some(player), Some(path)) = (&self.video_player, &self.book_path) {
            if self.info_file_size.as_ref().map(|(p, _)| p) != Some(path) {
                let size = std::fs::metadata(path).ok().map(|m| m.len());
                self.info_file_size = Some((path.clone(), size));
            }
            let name = path
                .file_name()
                .map(|n| display_name(&n.to_string_lossy()))
                .unwrap_or_default();
            rows.push(("名稱", name));
            if let Some(parent) = path.parent() {
                rows.push(("位置", location(parent)));
            }
            if let Some(Some(n)) = self.info_file_size.as_ref().map(|(_, s)| *s) {
                rows.push(("檔案大小", format_size(n)));
            }
            rows.push(("影片長度", format_video_time(player.duration_ms)));
        } else if let Some(view) = &self.document {
            if self.info_file_size.as_ref().map(|(p, _)| p) != Some(&view.path) {
                let size = std::fs::metadata(&view.path).ok().map(|m| m.len());
                self.info_file_size = Some((view.path.clone(), size));
            }
            let name = view.path.file_name().unwrap_or_default().to_string_lossy();
            rows.push(("名稱", display_name(&name)));
            if let Some(parent) = view.path.parent() {
                rows.push(("位置", location(parent)));
            }
            rows.push(("格式", view.doc.format.to_string()));
            if let Some(encoding) = view.doc.encoding {
                rows.push(("編碼", encoding.to_string()));
            }
            if let Some((_, Some(n))) = self.info_file_size {
                rows.push(("檔案大小", format_size(n)));
            }
            rows.push(("字數", view.doc.char_count.to_string()));
        } else if let Some(entry) = self.selected_thumb.and_then(|i| self.entries.get(i)) {
            rows.push(("名稱", display_name(&entry.name)));
            if let Some(parent) = entry.path.parent() {
                rows.push(("位置", location(parent)));
            }
            if entry.kind != EntryKind::Folder {
                rows.push(("檔案大小", format_size(entry.size)));
            }
            let modified: chrono::DateTime<chrono::Local> = entry.modified.into();
            rows.push(("修改日期", modified.format("%Y-%m-%d %H:%M").to_string()));
        }
        if rows.is_empty() {
            Vec::new()
        } else {
            vec![rows]
        }
    }

    /// 已解碼頁面的格式、尺寸等資訊；還沒解碼好就不加
    fn page_info_rows(&self, i: usize, rows: &mut Vec<(&'static str, String)>) {
        let Some(Slot::Ready(image)) = self.cache.get(&i) else {
            return;
        };
        if let Some(meta) = image.meta {
            rows.push(("格式", meta.format.to_string()));
            rows.push(("原始尺寸", format!("{} × {}", meta.width, meta.height)));
            if let Some(n) = meta.file_bytes {
                rows.push(("檔案大小", format_size(n)));
            }
        }
        if let Some((tex, _)) = image.frames.first() {
            rows.push((
                "顯示尺寸",
                format!("{} × {}", tex.size.x as u32, tex.size.y as u32),
            ));
        }
        if image.frames.len() > 1 {
            rows.push(("畫格數", image.frames.len().to_string()));
        }
    }

    fn image_info_window(&mut self, ctx: &egui::Context) {
        let lang = self.state.language;
        let sections = self.image_info_sections(ctx);
        let mut open = true;
        egui::Window::new(tr(lang, "圖片資訊"))
            .open(&mut open)
            .collapsible(true)
            .resizable(true)
            .default_width(320.0)
            .show(ctx, |ui| {
                if sections.is_empty() {
                    ui.label(tr(lang, "沒有選取的項目"));
                    return;
                }
                // 所有段落放在同一個表格裡，兩頁的欄位才會對齊；段落之間畫一列分隔線
                egui::Grid::new("image_info")
                    .num_columns(2)
                    .striped(true)
                    .show(ui, |ui| {
                        for (n, rows) in sections.iter().enumerate() {
                            if n > 0 {
                                ui.separator();
                                ui.separator();
                                ui.end_row();
                            }
                            for (label, value) in rows {
                                ui.label(tr(lang, label));
                                // 長路徑換行顯示，並可選取複製
                                ui.add(egui::Label::new(value.as_str()).wrap().selectable(true));
                                ui.end_row();
                            }
                        }
                    });
            });
        self.info_open = open;
    }

    fn magnifier_zoom(&self) -> f32 {
        self.state
            .magnifier_zoom
            .unwrap_or(MAGNIFIER_ZOOM_DEFAULT)
            .clamp(MAGNIFIER_ZOOM_MIN, MAGNIFIER_ZOOM_MAX)
    }

    fn magnifier_size(&self) -> f32 {
        self.state
            .magnifier_size
            .unwrap_or(MAGNIFIER_SIZE_DEFAULT)
            .clamp(MAGNIFIER_SIZE_MIN, MAGNIFIER_SIZE_MAX)
    }

    /// 「檢視 → 放大鏡設定」：兩個拉桿即時生效。拖動中只改記憶體，放開才寫檔，避免每一幀都寫設定檔。
    fn magnifier_settings_window(&mut self, ctx: &egui::Context) {
        let lang = self.state.language;
        let mut open = true;
        let mut zoom = self.magnifier_zoom();
        let mut size = self.magnifier_size();
        let mut save = false;
        egui::Window::new(tr(lang, "放大鏡設定"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                egui::Grid::new("magnifier_settings")
                    .num_columns(2)
                    .show(ui, |ui| {
                        ui.label(tr(lang, "放大倍率"));
                        let r = ui.add(
                            egui::Slider::new(&mut zoom, MAGNIFIER_ZOOM_MIN..=MAGNIFIER_ZOOM_MAX)
                                .step_by(0.5)
                                .suffix("×"),
                        );
                        save |= r.drag_stopped() || (r.changed() && !r.dragged());
                        ui.end_row();
                        ui.label(tr(lang, "放大鏡大小"));
                        let r = ui.add(
                            egui::Slider::new(&mut size, MAGNIFIER_SIZE_MIN..=MAGNIFIER_SIZE_MAX)
                                .step_by(10.0)
                                .suffix(" px"),
                        );
                        save |= r.drag_stopped() || (r.changed() && !r.dragged());
                        ui.end_row();
                    });
                ui.label(tr(lang, "閱讀時按滑鼠中鍵或工具列的 🔍 開關放大鏡"));
                if ui.button(tr(lang, "重設")).clicked() {
                    zoom = MAGNIFIER_ZOOM_DEFAULT;
                    size = MAGNIFIER_SIZE_DEFAULT;
                    save = true;
                }
            });
        self.state.magnifier_zoom = Some(zoom);
        self.state.magnifier_size = Some(size);
        if save || !open {
            self.state.save();
        }
        self.magnifier_settings_open = open;
    }

    fn filter_panel_ui(&mut self, ui: &mut egui::Ui) {
        let lang = self.state.language;
        let locked = self.filter_locked();
        let before = self.state.filter;
        // 側邊欄可以拉得很窄：文字一律不換行，放不下時由捲軸處理
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        ui.label(egui::RichText::new(tr(lang, "濾鏡")).strong());
        if locked {
            // 這行在捲動區外，英文版很長：讓它換行，免得把側邊欄撐寬
            ui.add(
                egui::Label::new(
                    egui::RichText::new(tr(lang, "動畫、影片與 PDF 不套用濾鏡")).weak(),
                )
                .wrap(),
            );
        }
        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_enabled_ui(!locked, |ui| {
                    let filter = &mut self.state.filter;
                    ui.checkbox(&mut filter.enabled, tr(lang, "啟用濾鏡"));
                    ui.spacing_mut().slider_width = 110.0;
                    egui::Grid::new("filter-sizes")
                        .num_columns(3)
                        .spacing(egui::vec2(6.0, 4.0))
                        .show(ui, |ui| {
                            let rows = [
                                (
                                    "縮放",
                                    &mut filter.scale,
                                    image_filter::SCALE_RANGE,
                                    filter.basis == FilterBasis::Scale,
                                ),
                                (
                                    "寬度",
                                    &mut filter.width,
                                    image_filter::SIDE_RANGE,
                                    matches!(
                                        filter.basis,
                                        FilterBasis::Width | FilterBasis::WidthHeight
                                    ),
                                ),
                                (
                                    "長度",
                                    &mut filter.height,
                                    image_filter::SIDE_RANGE,
                                    matches!(
                                        filter.basis,
                                        FilterBasis::Height | FilterBasis::WidthHeight
                                    ),
                                ),
                            ];
                            for (label, value, range, enabled) in rows {
                                ui.label(tr(lang, label));
                                ui.add_enabled(
                                    enabled,
                                    egui::DragValue::new(value).range(range.clone()),
                                );
                                ui.add_enabled(
                                    enabled,
                                    egui::Slider::new(value, range).show_value(false),
                                );
                                ui.end_row();
                            }
                        });
                    ui.add_space(4.0);
                    ui.label(tr(lang, "調整尺寸基準"));
                    ui.indent("filter-basis-indent", |ui| {
                        egui::Grid::new("filter-basis")
                            .num_columns(2)
                            .show(ui, |ui| {
                                for (n, basis) in FilterBasis::ALL.into_iter().enumerate() {
                                    let label = match basis {
                                        FilterBasis::Scale => "縮放",
                                        FilterBasis::WidthHeight => "寬,長",
                                        FilterBasis::Width => "寬",
                                        FilterBasis::Height => "長",
                                    };
                                    blue_radio_value(ui, &mut filter.basis, basis, tr(lang, label));
                                    if n % 2 == 1 {
                                        ui.end_row();
                                    }
                                }
                            });
                    });
                    ui.add_space(4.0);
                    ui.label(tr(lang, "調整尺寸濾鏡"));
                    ui.indent("filter-algo-indent", |ui| {
                        for algo in FilterAlgo::ALL {
                            blue_radio_value(ui, &mut filter.algo, algo, tr(lang, algo.label()));
                        }
                    });
                    ui.separator();
                    ui.label(egui::RichText::new(tr(lang, "明度")).strong());
                    ui.checkbox(&mut filter.tone_enabled, tr(lang, "啟用明度調整"));
                    ui.add_enabled_ui(filter.tone_enabled, |ui| {
                        egui::Grid::new("filter-tone")
                            .num_columns(3)
                            .spacing(egui::vec2(6.0, 4.0))
                            .show(ui, |ui| {
                                for (label, value) in [
                                    ("亮度", &mut filter.brightness),
                                    ("對比", &mut filter.contrast),
                                ] {
                                    ui.label(tr(lang, label));
                                    ui.add(
                                        egui::DragValue::new(value)
                                            .range(image_filter::BRIGHTNESS_RANGE),
                                    );
                                    ui.add(
                                        egui::Slider::new(value, image_filter::BRIGHTNESS_RANGE)
                                            .show_value(false),
                                    );
                                    ui.end_row();
                                }
                                // Gamma 以 0.20～5.00 顯示，內部存成百分比
                                let mut gamma = filter.gamma as f32 / 100.0;
                                let range = *image_filter::GAMMA_RANGE.start() as f32 / 100.0
                                    ..=*image_filter::GAMMA_RANGE.end() as f32 / 100.0;
                                ui.label("Gamma");
                                let a = ui.add(
                                    egui::DragValue::new(&mut gamma)
                                        .range(range.clone())
                                        .speed(0.01)
                                        .fixed_decimals(2),
                                );
                                let b = ui.add(
                                    egui::Slider::new(&mut gamma, range)
                                        .logarithmic(true)
                                        .show_value(false),
                                );
                                if a.changed() || b.changed() {
                                    filter.gamma = (gamma * 100.0).round() as u32;
                                }
                                ui.end_row();
                            });
                        ui.checkbox(&mut filter.auto_levels, tr(lang, "自動色階"));
                        if ui.button(tr(lang, "重設")).clicked() {
                            filter.brightness = 0;
                            filter.contrast = 0;
                            filter.gamma = 100;
                            filter.auto_levels = false;
                        }
                    });
                });
            });
        let after = self.state.filter;
        if after != before {
            if before.any_active() || after.any_active() {
                // 有影響畫面才需要重新解碼
                self.filter_changed_at = Some(Instant::now());
            } else {
                self.state.save();
            }
        }
    }

    fn reset_pages(&mut self) {
        self.cache.clear();
        self.failed_info.clear();
        self.page_gen.fetch_add(1, SeqCst); // 讓背景還在解的舊頁面作廢
    }

    /// 收下背景解碼完成的頁面，在這裡建立貼圖（每幀最多處理 4 頁，避免一次卡太久）
    fn poll_pages(&mut self, ctx: &egui::Context) {
        let cur = self.page_gen.load(SeqCst);
        let mut handled = 0;
        while handled < 4 {
            let Ok(res) = self.page_rx.try_recv() else {
                return;
            };
            handled += 1;
            if res.gen != cur || !matches!(self.cache.get(&res.index), Some(Slot::Pending)) {
                continue;
            }
            let index = res.index;
            let slot = match res.frames {
                Ok((frames, meta)) if !frames.is_empty() => {
                    let frames: Vec<(PageTexture, Duration)> = frames
                        .into_iter()
                        .enumerate()
                        .map(|(n, (tiled, delay))| {
                            let tiles = tiled
                                .tiles
                                .into_iter()
                                .enumerate()
                                .map(|(t, (img, rect))| {
                                    let tex = ctx.load_texture(
                                        format!("page{index}-{n}-{t}"),
                                        img,
                                        egui::TextureOptions::LINEAR,
                                    );
                                    (tex, rect)
                                })
                                .collect();
                            let size = egui::vec2(tiled.size[0] as f32, tiled.size[1] as f32);
                            (PageTexture { size, tiles }, delay)
                        })
                        .collect();
                    let duration = frames.iter().map(|(_, delay)| *delay).sum();
                    let bytes: usize = frames.iter().map(|(t, _)| t.bytes()).sum();
                    Slot::Ready(PageImage {
                        frames,
                        duration,
                        bytes,
                        meta: Some(meta),
                    })
                }
                Ok(_) => Slot::Failed("沒有可顯示的畫格".to_string()),
                Err(e) => Slot::Failed(e),
            };
            if matches!(slot, Slot::Failed(_)) {
                let tries = self.failed_info.get(&index).map_or(0, |(_, n)| *n);
                self.failed_info.insert(index, (Instant::now(), tries));
            }
            self.cache.insert(index, slot);
        }
        ctx.request_repaint(); // 還有沒處理完的，下一幀繼續
    }

    /// 要求載入某一頁：讀檔與解碼都在背景執行緒進行
    fn request_page(&mut self, i: usize) {
        match self.cache.get(&i) {
            Some(Slot::Failed(_)) => {
                // 讀取失敗（例如檔案剛好被別的程式暫時鎖住）：過 2 秒自動重試，最多重試 2 次
                let retry = self.failed_info.get(&i).is_some_and(|(at, tries)| {
                    *tries < 2 && at.elapsed() >= Duration::from_secs(2)
                });
                if !retry {
                    return;
                }
                if let Some(info) = self.failed_info.get_mut(&i) {
                    info.1 += 1;
                }
                self.cache.remove(&i);
            }
            Some(_) => return,
            None => {}
        }
        let gen = self.page_gen.load(SeqCst);
        let filter = self.page_filter();
        let slot = match self.book.as_ref() {
            None => Slot::Failed("尚未開啟任何檔案".to_string()),
            Some(b) => match b.page_source(i, self.book_path.as_deref()) {
                Ok(source) => {
                    let job = PageJob {
                        gen,
                        index: i,
                        source,
                        filter,
                    };
                    if self.page_tx.send(job).is_ok() {
                        Slot::Pending
                    } else {
                        Slot::Failed("背景解碼執行緒已停止".to_string())
                    }
                }
                Err(e) => Slot::Failed(e),
            },
        };
        self.cache.insert(i, slot);
    }

    /// 目前快取中的頁面貼圖大約佔多少記憶體
    fn cache_bytes(&self) -> usize {
        self.cache
            .values()
            .map(|s| match s {
                Slot::Ready(img) => img.bytes,
                _ => 0,
            })
            .sum()
    }

    /// 目前畫面上顯示哪幾頁（依閱讀順序，先看的在前）。
    /// 資料夾模式以影片作為分界，每段連續圖片各自從第一張開始兩張配對。
    fn visible_pages(&mut self, _ctx: &egui::Context) -> Vec<usize> {
        let len = self.book_len();
        if len == 0 {
            return vec![];
        }
        let requested = self.page.min(len - 1);
        if !self.spread {
            self.page = requested;
            self.request_page(requested);
            return vec![requested];
        }

        // 普通資料夾：影片會切斷圖片配對；壓縮檔與 PDF 繼續使用一般連續配對。
        // 只借用清單來計算，不再每一幀複製整份檔案清單。
        let folder_pages: Option<Vec<usize>> = match &self.book {
            Some(Book::Folder { files }) => {
                let media = &self.folder_media;
                let selected = &files[requested];
                media
                    .iter()
                    .position(|entry| &entry.path == selected)
                    .and_then(|media_pos| {
                        let mut run_start = media_pos;
                        while run_start > 0 && media[run_start - 1].kind == EntryKind::Image {
                            run_start -= 1;
                        }
                        let mut run_end = media_pos + 1;
                        while run_end < media.len() && media[run_end].kind == EntryKind::Image {
                            run_end += 1;
                        }
                        let offset = media_pos - run_start;
                        let cover_is_alone = self.cover_alone && run_start == 0;
                        let group_start = if cover_is_alone {
                            if offset == 0 {
                                run_start
                            } else {
                                run_start + 1 + ((offset - 1) / 2) * 2
                            }
                        } else {
                            run_start + (offset / 2) * 2
                        };
                        let group_size = if cover_is_alone && group_start == run_start {
                            1
                        } else {
                            2
                        };
                        let group_end = (group_start + group_size).min(run_end);
                        let mut pages = Vec::new();
                        for entry in &media[group_start..group_end] {
                            if let Some(index) = files.iter().position(|path| path == &entry.path) {
                                pages.push(index);
                            }
                        }
                        (!pages.is_empty()).then_some(pages)
                    })
            }
            _ => None,
        };
        if let Some(pages) = folder_pages {
            self.page = pages[0];
            for &i in &pages {
                self.request_page(i);
            }
            return pages;
        }

        let pages = reader_layout::group_pages(requested, len, true, self.cover_alone);
        self.page = pages.first().copied().unwrap_or(requested);
        for &i in &pages {
            self.request_page(i);
        }
        pages
    }

    /// 資料夾閱讀時，第 `index` 頁對應的檔案路徑
    fn folder_file_at(&self, index: usize) -> Option<PathBuf> {
        match &self.book {
            Some(Book::Folder { files }) => files.get(index).cloned(),
            _ => None,
        }
    }

    /// 資料夾閱讀時，某個檔案路徑對應的頁碼
    fn folder_index_of(&self, path: &Path) -> Option<usize> {
        match &self.book {
            Some(Book::Folder { files }) => files.iter().position(|p| p == path),
            _ => None,
        }
    }

    fn go_next(&mut self, ctx: &egui::Context) {
        if matches!(self.book, Some(Book::Folder { .. })) && self.book_path.is_some() {
            let current = self.folder_file_at(self.page);
            if let Some(current) = current {
                let pos = self
                    .folder_media
                    .iter()
                    .position(|entry| entry.path == current);
                if let Some(pos) = pos {
                    let current_group = self.visible_pages(ctx);
                    let last_path = current_group
                        .last()
                        .and_then(|i| self.folder_file_at(*i))
                        .unwrap_or(current);
                    let last_pos = self
                        .folder_media
                        .iter()
                        .position(|entry| entry.path == last_path)
                        .unwrap_or(pos);
                    if let Some(next) = self.folder_media.get(last_pos + 1).cloned() {
                        if next.kind == EntryKind::Video {
                            self.folder_media_pos = Some(last_pos + 1);
                            self.open_video(next.path);
                        } else if let Some(index) = self.folder_index_of(&next.path) {
                            self.page = index;
                        }
                        return;
                    }
                }
            }
        }
        let n = self.visible_pages(ctx).len().max(1);
        if self.page + n < self.book_len() {
            self.page += n;
        } else {
            self.switch_book(true);
        }
    }

    /// PageUp/PageDown move by content pages, then the display layer aligns the
    /// destination to the relevant spread. Large jumps stay within this book.
    fn jump_pages(&mut self, forward: bool, count: usize) {
        let len = self.book_len();
        if len == 0 {
            return;
        }
        let last = len - 1;
        self.page = if forward {
            self.page.saturating_add(count).min(last)
        } else {
            self.page.saturating_sub(count)
        };
    }

    fn go_prev(&mut self, ctx: &egui::Context) {
        if matches!(self.book, Some(Book::Folder { .. })) && self.book_path.is_some() {
            let current = self.folder_file_at(self.page);
            if let Some(current) = current {
                if let Some(pos) = self
                    .folder_media
                    .iter()
                    .position(|entry| entry.path == current)
                {
                    let current_group = self.visible_pages(ctx);
                    let first_path = current_group
                        .first()
                        .and_then(|i| self.folder_file_at(*i))
                        .unwrap_or(current);
                    let first_pos = self
                        .folder_media
                        .iter()
                        .position(|entry| entry.path == first_path)
                        .unwrap_or(pos);
                    if first_pos > 0 {
                        let prev = self.folder_media[first_pos - 1].clone();
                        if prev.kind == EntryKind::Video {
                            self.folder_media_pos = Some(first_pos - 1);
                            self.open_video(prev.path);
                        } else if let Some(index) = self.folder_index_of(&prev.path) {
                            self.page = index;
                        }
                        return;
                    }
                    self.switch_book(false);
                    return;
                }
            }
        }
        let p = self.page;
        if p == 0 {
            self.switch_book(false);
            return;
        }
        if !self.spread {
            self.page = p - 1;
            return;
        }
        self.page = reader_layout::previous_group_start(p, self.book_len(), true, self.cover_alone)
            .unwrap_or(p - 1);
    }

    /// 和目前這本同層的所有「書」（依目前排序）：
    /// 壓縮檔 → 同資料夾內的壓縮檔；資料夾 → 上層資料夾內的其他子資料夾
    fn sibling_books(&self, cur: &Path) -> Vec<PathBuf> {
        let parent = match cur.parent() {
            Some(p) if p.as_os_str().is_empty() => Path::new("."),
            Some(p) => p,
            None => return Vec::new(),
        };
        if cur.is_dir() {
            let Ok(rd) = std::fs::read_dir(parent) else {
                return Vec::new();
            };
            let mut dirs: Vec<(String, SystemTime, PathBuf)> = rd
                .flatten()
                .filter(|e| entry_is_dir(e) && !is_hidden(e))
                .map(|e| {
                    let modified = e
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(UNIX_EPOCH);
                    (
                        e.file_name().to_string_lossy().to_string(),
                        modified,
                        e.path(),
                    )
                })
                .collect();
            let spec = self.sort;
            dirs.sort_by(|a, b| {
                let ord = match spec.key {
                    SortKey::Modified => a.1.cmp(&b.1).then_with(|| natural_cmp(&a.0, &b.0)),
                    SortKey::Size => natural_cmp(&a.0, &b.0),
                    _ => natural_cmp(&a.0, &b.0),
                };
                if spec.asc {
                    ord
                } else {
                    ord.reverse()
                }
            });
            dirs.into_iter().map(|d| d.2).collect()
        } else {
            let mut v: Vec<FileEntry> = scan_dir(parent)
                .into_iter()
                .filter(|e| {
                    matches!(
                        e.kind,
                        EntryKind::Archive | EntryKind::Pdf | EntryKind::Video
                    )
                })
                .collect();
            sort_entries(&mut v, self.sort);
            v.into_iter().map(|e| e.path).collect()
        }
    }

    /// 讀完一本再按下一頁 → 開下一本（從第一頁）；
    /// 在第一頁按上一頁 → 開上一本（同樣從第一頁）。空書會自動跳過。
    fn switch_book(&mut self, forward: bool) {
        // 避免按住按鍵時連續跳過好幾本
        if let Some(t) = self.last_switch {
            if t.elapsed() < Duration::from_millis(500) {
                return;
            }
        }
        self.last_switch = Some(Instant::now());

        let Some(cur) = self.book_path.clone() else {
            return;
        };
        let list = self.sibling_books(&cur);
        let Some(pos) = list.iter().position(|p| p.file_name() == cur.file_name()) else {
            return;
        };
        let candidates: Vec<PathBuf> = if forward {
            list[pos + 1..].to_vec()
        } else {
            list[..pos].iter().rev().cloned().collect()
        };
        let start = NavStart::First;

        for cand in candidates {
            if cand
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| VIDEO_EXTS.contains(&e.to_ascii_lowercase().as_str()))
            {
                self.open_video(cand);
                return;
            }
            if cand
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
            {
                self.nav_start = Some(start);
                self.start_open_pdf(cand);
                return;
            }
            if let Some(kind) = detect_archive(&cand) {
                if kind != ArcKind::Zip {
                    // RAR / 7z 要在背景解壓縮，完成後才會切換
                    self.nav_start = Some(start);
                    self.start_extract(cand, kind);
                    return;
                }
            }
            if let Ok((book, effective, _)) = Book::open(&cand, self.sort) {
                self.nav_start = Some(start);
                self.install_book(book, effective, None);
                return;
            }
        }

        let msg = if forward {
            "已經是最後一個，沒有下一個檔案 / 資料夾了"
        } else {
            "已經是第一個，沒有上一個檔案 / 資料夾了"
        };
        self.notice = Some((msg.to_string(), Instant::now()));
    }

    /// 在縮圖預覽模式下，切換到目前資料夾的上一個或下一個同層資料夾。
    fn switch_browse_folder(&mut self, forward: bool) {
        let Some(cur) = self.browse_dir.clone() else {
            return;
        };
        let siblings = self.sibling_books(&cur);
        let cur_name = cur.file_name();
        let Some(pos) = siblings
            .iter()
            .position(|path| path == &cur || path.file_name() == cur_name)
        else {
            return;
        };
        let next = if forward {
            siblings.get(pos + 1)
        } else {
            pos.checked_sub(1).and_then(|i| siblings.get(i))
        };
        if let Some(next) = next {
            self.browse_to(next.clone());
            self.scroll_to_selected = false;
        } else {
            let msg = if forward {
                "已經是最後一個，沒有下一個資料夾了"
            } else {
                "已經是第一個，沒有上一個資料夾了"
            };
            self.notice = Some((msg.to_string(), Instant::now()));
        }
    }

    fn go_first(&mut self) {
        self.page = 0;
    }

    fn go_last(&mut self) {
        self.page = self.book_len().saturating_sub(1);
    }

    // ── 右側：縮圖瀏覽 ──

    fn thumbs_ui(&mut self, ui: &mut egui::Ui, actions: &mut Vec<UiAction>) {
        let lang = self.state.language;
        let can_paste = self.file_clipboard.is_some() && self.browse_dir.is_some();
        let dir_text = self
            .browse_dir
            .as_ref()
            .map(|d| d.display().to_string())
            .unwrap_or_default();
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(dir_text).color(egui::Color32::LIGHT_GRAY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(
                    egui::Slider::new(&mut self.thumb_size, THUMB_SIZE_MIN..=THUMB_SIZE_MAX)
                        .show_value(false),
                );
                ui.label(tr(self.state.language, "縮圖大小"));
            });
        });
        ui.separator();

        if self.entries.is_empty() {
            let message = if self.browse_scan.is_some() {
                "正在讀取資料夾…"
            } else {
                "這個資料夾裡沒有支援的檔案"
            };
            // 空資料夾也能在空白處按右鍵貼上
            let background = ui.interact(
                ui.available_rect_before_wrap(),
                ui.id().with("empty-folder-background"),
                egui::Sense::click(),
            );
            background.context_menu(|ui| empty_area_context_menu(ui, lang, can_paste, actions));
            ui.centered_and_justified(|ui| {
                // 文字不可選取：可選取的標籤會吃掉整塊區域的點擊，右鍵選單就叫不出來
                ui.add(egui::Label::new(tr(self.state.language, message)).selectable(false));
            });
            return;
        }

        // Ctrl+滾輪：等於拖動「縮圖大小」滑桿（往上放大、往下縮小，範圍與滑桿相同）
        if ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
            let steps = ctrl_wheel_steps(ui.ctx(), &mut self.zoom_wheel_accum);
            if steps != 0 {
                self.thumb_size = (self.thumb_size + steps as f32 * THUMB_SIZE_STEP)
                    .clamp(THUMB_SIZE_MIN, THUMB_SIZE_MAX);
            }
        }
        let (ctrl_down, shift_down) =
            ui.input(|i| (i.modifiers.command || i.modifiers.ctrl, i.modifiers.shift));

        let cell_w = self.thumb_size + 24.0;
        let box_h = self.thumb_size * 0.75;
        let cell_h = box_h + 76.0;
        let avail_w = ui.available_width();
        let cols = ((avail_w / cell_w).floor() as usize).max(1);
        self.thumb_cols = cols;
        let n = self.entries.len();
        let rows = n.div_ceil(cols);
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        let mut visible: Vec<PathBuf> = Vec::new();
        let mut new_jobs: Vec<ThumbJob> = Vec::new();

        let previous_style = apply_page_scrollbar_style(ui);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            // 拖曳是用來框選的；ScrollArea 內建的「拖曳捲動」（觸控螢幕用）會搶走空白處的拖曳
            .drag_to_scroll(false)
            .show_viewport(ui, |ui, viewport| {
                // 整個縮圖區（含最後一列之後的空白）是一塊可以點擊與拖曳的背景：
                // 點空白處取消選取、右鍵叫出「貼上」、按住拖曳拉出框選。
                // 背景要比縮圖先登記，縮圖才會蓋在上面優先接收點擊。
                let content_h = (rows as f32 * cell_h).max(viewport.height());
                let (rect, background) = ui.allocate_exact_size(
                    egui::vec2(avail_w, content_h),
                    egui::Sense::click_and_drag(),
                );
                // 用鍵盤移動選取時，捲動到選到的那一格
                if self.scroll_to_selected {
                    self.scroll_to_selected = false;
                    if let Some(sidx) = self.selected_thumb {
                        let target = egui::Rect::from_min_size(
                            rect.min
                                + egui::vec2(
                                    (sidx % cols) as f32 * cell_w,
                                    (sidx / cols) as f32 * cell_h,
                                ),
                            egui::vec2(cell_w, cell_h),
                        );
                        ui.scroll_to_rect(target, None);
                        ui.ctx().request_repaint();
                    }
                }
                let first = (viewport.min.y / cell_h).floor().max(0.0) as usize;
                let last = ((viewport.max.y / cell_h).ceil().max(0.0) as usize).min(rows);
                let painter = ui.painter().clone();
                let mut expanded_label: Option<(usize, egui::Rect, String, EntryKind)> = None;

                for row in first..last {
                    for col in 0..cols {
                        let idx = row * cols + col;
                        if idx >= n {
                            break;
                        }
                        let cell = egui::Rect::from_min_size(
                            rect.min + egui::vec2(col as f32 * cell_w, row as f32 * cell_h),
                            egui::vec2(cell_w, cell_h),
                        );
                        let path = self.entries[idx].path.clone();

                        // 第一次看到才請背景執行緒產生縮圖
                        if !self.thumbs.contains_key(&path) {
                            self.thumbs.insert(path.clone(), Thumb::Pending);
                            new_jobs.push(ThumbJob {
                                path: path.clone(),
                                gen: self.thumb_gen.load(SeqCst),
                            });
                        }
                        visible.push(path.clone());

                        let resp =
                            ui.interact(cell, ui.id().with(("thumb", idx)), egui::Sense::click());
                        let selected = self.selection.contains(&idx);
                        if selected {
                            painter.rect_filled(
                                cell.shrink(2.0),
                                4.0,
                                egui::Color32::from_rgb(80, 80, 220),
                            );
                        } else if resp.hovered() {
                            painter.rect_filled(
                                cell.shrink(2.0),
                                4.0,
                                egui::Color32::from_gray(40),
                            );
                        }

                        let area = egui::Rect::from_min_size(
                            cell.min + egui::vec2(8.0, 6.0),
                            egui::vec2(cell_w - 16.0, box_h),
                        );
                        let is_folder = self.entries[idx].kind == EntryKind::Folder;
                        let img_area = if is_folder {
                            // 資料夾：畫一個資料夾外框，裡面放第一張圖的縮圖
                            let body = egui::Rect::from_min_max(
                                area.min + egui::vec2(0.0, 14.0),
                                area.max,
                            );
                            let tab = egui::Rect::from_min_size(
                                area.min,
                                egui::vec2(area.width() * 0.4, 20.0),
                            );
                            painter.rect_filled(tab, 4.0, egui::Color32::from_rgb(190, 150, 60));
                            painter.rect_filled(body, 6.0, egui::Color32::from_rgb(220, 175, 70));
                            body.shrink(8.0)
                        } else {
                            area
                        };
                        match self.thumbs.get(&path) {
                            Some(Thumb::Ready(tex)) => {
                                let ts = tex.size_vec2();
                                let s = (img_area.width() / ts.x).min(img_area.height() / ts.y);
                                let r = egui::Rect::from_center_size(img_area.center(), ts * s);
                                painter.image(tex.id(), r, uv, egui::Color32::WHITE);
                            }
                            other => {
                                if !is_folder {
                                    painter.rect_filled(
                                        area.shrink(4.0),
                                        4.0,
                                        egui::Color32::from_gray(32),
                                    );
                                    let label = match other {
                                        Some(Thumb::Pending) => "…".to_string(),
                                        _ => self.entries[idx].ext.to_uppercase(),
                                    };
                                    painter.text(
                                        area.center(),
                                        egui::Align2::CENTER_CENTER,
                                        label,
                                        egui::FontId::proportional(18.0),
                                        egui::Color32::GRAY,
                                    );
                                }
                            }
                        }
                        let label_rect = egui::Rect::from_min_max(
                            egui::pos2(cell.left() + 5.0, area.bottom() + 4.0),
                            egui::pos2(cell.right() - 5.0, cell.bottom() - 3.0),
                        );
                        let label = display_name(&self.entries[idx].name);
                        let kind = self.entries[idx].kind;
                        // 只選一個時才展開完整檔名，多選時展開會蓋住其他選取的項目
                        if self.selected_thumb == Some(idx) && self.selection.len() == 1 {
                            expanded_label = Some((idx, label_rect, label, kind));
                        } else {
                            Self::paint_thumbnail_label(&painter, label_rect, &label, kind, false);
                        }

                        // 右鍵點在沒選取的項目上：改成只選它（和 Windows 檔案總管相同）
                        if resp.secondary_clicked() && !self.selection.contains(&idx) {
                            self.select_single(Some(idx));
                        }
                        resp.context_menu(|ui| {
                            let targets = self.menu_targets(idx);
                            let fav = self.favorite_flags(&targets);
                            file_context_menu(ui, lang, can_paste, &path, &targets, fav, actions);
                        });
                        let clicked = resp.clicked();
                        let dbl = resp.double_clicked();
                        let entry = &self.entries[idx];
                        let _ = resp.on_hover_ui(|ui| {
                            ui.label(format_entry_info(entry));
                        });
                        if dbl {
                            actions.push(UiAction::Open(path));
                        } else if clicked {
                            // Ctrl+點選：加入或移除這一個；Shift+點選：從起點選到這裡；單純點選：只選這一個
                            if ctrl_down {
                                self.toggle_selected(idx);
                            } else if shift_down {
                                let anchor = self.select_anchor.unwrap_or(idx);
                                self.select_range(anchor, idx);
                            } else {
                                self.select_single(Some(idx));
                            }
                        }
                    }
                }

                // 所有卡片完成繪製後再畫展開名稱，確保它能覆蓋相鄰縮圖。
                if let Some((idx, label_rect, label, kind)) = expanded_label {
                    let full = Self::thumbnail_name_galley(&painter, &label, cell_w, usize::MAX);
                    let overlay_rect = egui::Rect::from_min_size(
                        label_rect.min - egui::vec2(5.0, 4.0),
                        egui::vec2(cell_w, full.size().y + 12.0),
                    );
                    painter.rect_filled(overlay_rect, 4.0, egui::Color32::from_rgb(80, 80, 220));
                    Self::paint_thumbnail_label(
                        &painter,
                        overlay_rect.shrink2(egui::vec2(5.0, 6.0)),
                        &label,
                        kind,
                        true,
                    );
                    let response = ui.interact(
                        overlay_rect,
                        ui.id().with(("expanded-thumb-name", idx)),
                        egui::Sense::click(),
                    );
                    if response.double_clicked() {
                        if let Some(entry) = self.entries.get(idx) {
                            actions.push(UiAction::Open(entry.path.clone()));
                        }
                    }
                }

                // ── 空白處：點擊取消選取、右鍵貼上、拖曳框選 ──
                if background.clicked() && !ctrl_down && !shift_down {
                    self.select_single(None);
                }
                background.context_menu(|ui| empty_area_context_menu(ui, lang, can_paste, actions));
                if background.drag_started() {
                    if let Some(origin) = ui.input(|i| i.pointer.press_origin()) {
                        let base = if ctrl_down {
                            self.selection.clone()
                        } else {
                            BTreeSet::new()
                        };
                        self.rubber_band = Some((origin - rect.min, base));
                    }
                }
                if background.drag_stopped() {
                    self.rubber_band = None;
                }
                if let (Some((start, base)), Some(pointer)) = (
                    self.rubber_band.clone(),
                    ui.input(|i| i.pointer.latest_pos()),
                ) {
                    // 拖到可見範圍的上下緣外時自動捲動
                    let clip = ui.clip_rect();
                    let scroll = if pointer.y > clip.bottom() {
                        -(pointer.y - clip.bottom()).min(40.0)
                    } else if pointer.y < clip.top() {
                        (clip.top() - pointer.y).min(40.0)
                    } else {
                        0.0
                    };
                    if scroll != 0.0 {
                        ui.scroll_with_delta(egui::vec2(0.0, scroll));
                        ui.ctx().request_repaint();
                    }
                    let band = egui::Rect::from_two_pos(rect.min + start, pointer).intersect(rect);
                    let covered = thumbs_in_band(
                        band.translate(-rect.min.to_vec2()),
                        cell_w,
                        cell_h,
                        cols,
                        n,
                    );
                    self.selection = base.union(&covered).copied().collect();
                    if let Some(&last) = covered.last() {
                        self.selected_thumb = Some(last);
                        self.select_anchor = covered.first().copied();
                    }
                    painter.rect(
                        band,
                        0.0,
                        egui::Color32::from_rgba_unmultiplied(80, 80, 220, 50),
                        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(120, 120, 240)),
                    );
                }
            });
        restore_ui_style(ui, previous_style);

        // 這一幀新要求的縮圖：越靠近畫面左上角的越先處理（佇列後進先出，所以倒著放入）
        for job in new_jobs.into_iter().rev() {
            for dropped in self.job_queue.push(job, THUMB_QUEUE_MAX) {
                // 等太久被丟掉的，下次看到時再重新要求
                self.thumbs.remove(&dropped.path);
            }
        }

        if self.thumbs.len() > THUMB_CACHE_MAX {
            let keep: HashSet<&PathBuf> = visible.iter().collect();
            self.thumbs.retain(|k, _| keep.contains(k));
        }
    }

    // ── 左側：檔案清單 ──

    fn thumbnail_name_galley(
        painter: &egui::Painter,
        name: &str,
        cell_width: f32,
        max_rows: usize,
    ) -> std::sync::Arc<egui::Galley> {
        let font_id = egui::FontId::proportional(13.0);
        let mut job = egui::text::LayoutJob::default();
        job.append(
            name,
            0.0,
            egui::TextFormat::simple(font_id, egui::Color32::WHITE),
        );
        job.halign = egui::Align::Center;
        // 與標題框左右各留 5 px，再為第一行的圖示預留空間。
        job.wrap.max_width = (cell_width - 56.0).max(20.0);
        job.wrap.max_rows = max_rows;
        job.wrap.break_anywhere = true;
        job.wrap.overflow_character = Some('…');
        painter.layout_job(job)
    }

    fn paint_thumbnail_label(
        painter: &egui::Painter,
        rect: egui::Rect,
        name: &str,
        kind: EntryKind,
        expanded: bool,
    ) {
        let icon_w = 20.0;
        let gap = 3.0;
        let font_id = egui::FontId::proportional(13.0);
        let mut job = egui::text::LayoutJob::default();
        job.append(
            name,
            0.0,
            egui::TextFormat::simple(font_id, egui::Color32::WHITE),
        );
        job.halign = egui::Align::Center;
        // 固定文字區寬度，避免長檔名或圖示伸出卡片。文字從標題框頂端開始。
        job.wrap.max_width = (rect.width() - icon_w - gap * 2.0).max(20.0);
        job.wrap.max_rows = if expanded { usize::MAX } else { 3 };
        job.wrap.break_anywhere = true;
        job.wrap.overflow_character = Some('…');
        let galley = painter.layout_job(job);
        // Galley 以中心 X 對齊卡片，並向右移半個圖示寬度；這樣圖示可放在
        // 第一行文字之前，同時整個「圖示 + 首行」仍留在卡片內。
        let text_origin = egui::pos2(rect.center().x + (icon_w + gap) * 0.5, rect.top());
        let first_row = galley.rows.first();
        let first_row_left = first_row.map_or(0.0, |row| row.rect.left());
        let first_row_center_y = first_row.map_or(9.0, |row| row.rect.center().y);
        let icon_rect = egui::Rect::from_min_size(
            egui::pos2(
                text_origin.x + first_row_left - gap - icon_w,
                rect.top() + first_row_center_y - 9.0,
            ),
            egui::vec2(icon_w, 18.0),
        );
        Self::paint_file_type_icon(painter, icon_rect, kind);
        painter.galley(text_origin, galley, egui::Color32::WHITE);
    }

    fn file_list_ui(&mut self, ui: &mut egui::Ui, actions: &mut Vec<UiAction>) {
        ui.horizontal(|ui| {
            let clear_width = if self.search_query.is_empty() {
                0.0
            } else {
                ui.spacing().interact_size.x + ui.spacing().item_spacing.x
            };
            let search_width = (ui.available_width() - clear_width).max(48.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.search_query)
                    .id(egui::Id::new(SEARCH_BOX_ID))
                    .hint_text(tr(self.state.language, "搜尋檔案…"))
                    .desired_width(search_width)
                    .clip_text(true),
            );
            if !self.search_query.is_empty() && ui.small_button("×").clicked() {
                self.search_query.clear();
            }
        });
        let in_archive = matches!(
            self.book,
            Some(Book::Zip { .. }) | Some(Book::Extracted { .. })
        );
        if in_archive {
            ui.label(
                egui::RichText::new(tr(self.state.language, "壓縮檔內容（點選跳到該頁）"))
                    .color(egui::Color32::LIGHT_GRAY),
            );
            self.archive_list_ui(ui, actions);
        } else {
            self.dir_list_ui(ui, actions);
        }
    }

    /// 以 Windows 檔案總管風格圖示呈現項目類型。
    fn file_type_icon(ui: &mut egui::Ui, kind: EntryKind) {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(20.0, 18.0), egui::Sense::hover());
        let p = ui.painter();
        Self::paint_file_type_icon(p, rect, kind);
    }

    fn paint_file_type_icon(p: &egui::Painter, rect: egui::Rect, kind: EntryKind) {
        let x = rect.left() + 1.0;
        let y = rect.top() + 1.0;
        let stroke = egui::Stroke::new(0.8_f32, egui::Color32::from_rgb(105, 112, 122));

        if kind == EntryKind::Folder {
            let gold = egui::Color32::from_rgb(255, 197, 55);
            p.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x + 1.0, y + 5.0),
                    egui::pos2(x + 17.0, y + 15.0),
                ),
                1.5,
                gold,
            );
            p.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x + 2.0, y + 3.0),
                    egui::pos2(x + 9.0, y + 7.0),
                ),
                1.0,
                egui::Color32::from_rgb(255, 215, 94),
            );
            p.line_segment(
                [egui::pos2(x + 1.0, y + 5.0), egui::pos2(x + 17.0, y + 5.0)],
                stroke,
            );
            p.line_segment(
                [egui::pos2(x + 1.0, y + 5.0), egui::pos2(x + 1.0, y + 15.0)],
                stroke,
            );
            p.line_segment(
                [
                    egui::pos2(x + 1.0, y + 15.0),
                    egui::pos2(x + 17.0, y + 15.0),
                ],
                stroke,
            );
            p.line_segment(
                [
                    egui::pos2(x + 17.0, y + 5.0),
                    egui::pos2(x + 17.0, y + 15.0),
                ],
                stroke,
            );
            return;
        }

        let paper =
            egui::Rect::from_min_max(egui::pos2(x + 3.0, y), egui::pos2(x + 15.0, y + 16.0));
        p.rect_filled(paper, 1.0, egui::Color32::from_rgb(250, 251, 253));
        p.rect_stroke(paper, 1.0, stroke);
        p.line_segment(
            [egui::pos2(x + 11.0, y), egui::pos2(x + 11.0, y + 4.0)],
            stroke,
        );
        p.line_segment(
            [egui::pos2(x + 11.0, y + 4.0), egui::pos2(x + 15.0, y + 4.0)],
            stroke,
        );

        match kind {
            EntryKind::Image => {
                p.rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(x + 5.0, y + 7.0),
                        egui::pos2(x + 13.0, y + 13.0),
                    ),
                    0.5,
                    egui::Color32::from_rgb(205, 233, 247),
                );
                p.circle_filled(
                    egui::pos2(x + 11.0, y + 8.5),
                    1.0,
                    egui::Color32::from_rgb(250, 190, 63),
                );
                p.add(egui::Shape::convex_polygon(
                    vec![
                        egui::pos2(x + 5.5, y + 12.5),
                        egui::pos2(x + 8.5, y + 9.5),
                        egui::pos2(x + 11.0, y + 12.5),
                    ],
                    egui::Color32::from_rgb(80, 166, 98),
                    egui::Stroke::NONE,
                ));
            }
            EntryKind::Archive => {
                p.rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(x + 8.0, y + 5.0),
                        egui::pos2(x + 10.0, y + 15.0),
                    ),
                    0.0,
                    egui::Color32::from_rgb(40, 115, 190),
                );
                for zy in [6.0, 9.0, 12.0] {
                    p.line_segment(
                        [egui::pos2(x + 8.0, y + zy), egui::pos2(x + 10.0, y + zy)],
                        egui::Stroke::new(0.6_f32, egui::Color32::WHITE),
                    );
                }
            }
            EntryKind::Pdf => {
                p.rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(x + 4.0, y + 9.0),
                        egui::pos2(x + 14.0, y + 14.0),
                    ),
                    0.5,
                    egui::Color32::from_rgb(190, 48, 45),
                );
                p.text(
                    egui::pos2(x + 9.0, y + 11.5),
                    egui::Align2::CENTER_CENTER,
                    "PDF",
                    egui::FontId::proportional(4.5),
                    egui::Color32::WHITE,
                );
            }
            EntryKind::Video => {
                p.text(
                    egui::pos2(x + 9.0, y + 10.0),
                    egui::Align2::CENTER_CENTER,
                    "▶",
                    egui::FontId::proportional(8.0),
                    egui::Color32::from_rgb(46, 118, 196),
                );
            }
            EntryKind::Document => {
                for (i, width) in [7.0, 8.0, 8.0, 5.0].into_iter().enumerate() {
                    let ly = y + 5.5 + i as f32 * 2.5;
                    p.line_segment(
                        [egui::pos2(x + 5.0, ly), egui::pos2(x + 5.0 + width, ly)],
                        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(84, 124, 176)),
                    );
                }
            }
            EntryKind::Folder => unreachable!(),
        }
    }

    /// 目前資料夾裡的圖片 / 壓縮檔 / 子資料夾
    fn dir_list_ui(&mut self, ui: &mut egui::Ui, actions: &mut Vec<UiAction>) {
        let parent = self
            .browse_dir
            .as_ref()
            .and_then(|d| d.parent().map(|p| p.to_path_buf()));
        let has_parent = parent.is_some();
        let offset = has_parent as usize;
        let lang = self.state.language;
        let can_paste = self.file_clipboard.is_some() && self.browse_dir.is_some();
        // 右鍵選單只在預覽模式（沒有開啟任何檔案）提供，避免對正在看的檔案動手
        let list_menu = !self.reading() && self.loading.is_none();
        let query = self.search_query.trim().to_lowercase();
        let filtered: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| (query.is_empty() || e.name_lower.contains(&query)).then_some(i))
            .collect();
        let total = filtered.len() + offset;
        let row_h = ui.text_style_height(&egui::TextStyle::Body) + ui.spacing().item_spacing.y;
        let current_file: Option<PathBuf> = match (&self.book, &self.book_path) {
            (Some(Book::Folder { files }), _) => files.get(self.page).cloned(),
            (Some(_), Some(p)) | (None, Some(p)) if self.reading() => Some(p.clone()),
            _ => None,
        };

        // 目前這一張換了（例如用鍵盤翻頁）就捲動清單，讓它維持在可見範圍
        let cur_row = current_file
            .as_ref()
            .and_then(|c| self.entries.iter().position(|e| &e.path == c))
            .map(|i| i + offset);
        let mut area = egui::ScrollArea::both().auto_shrink([false, false]);
        if let Some(r) = cur_row {
            if self.list_seen != r {
                area = area.vertical_scroll_offset(
                    (r as f32 * row_h - ui.available_height() / 2.0).max(0.0),
                );
                self.list_seen = r;
            }
        }

        area.show_rows(ui, row_h, total, |ui, range| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            for row in range {
                if has_parent && row == 0 {
                    let mut clicked = false;
                    ui.horizontal(|ui| {
                        Self::file_type_icon(ui, EntryKind::Folder);
                        clicked = ui.selectable_label(false, "..").clicked();
                    });
                    if clicked {
                        if let Some(p) = &parent {
                            actions.push(UiAction::Browse(p.clone()));
                        }
                    }
                    continue;
                }
                let entry_index = filtered[row - offset];
                let e = &self.entries[entry_index];
                let selected = current_file.as_ref() == Some(&e.path)
                    || (!self.reading()
                        && self.loading.is_none()
                        && self.selection.contains(&entry_index));
                let mut clicked = false;
                let mut double_clicked = false;
                ui.horizontal(|ui| {
                    Self::file_type_icon(ui, e.kind);
                    let resp = ui.selectable_label(selected, display_name(&e.name));
                    clicked = resp.clicked();
                    double_clicked = resp.double_clicked();
                    if list_menu {
                        resp.context_menu(|ui| {
                            let targets = self.menu_targets(entry_index);
                            let fav = self.favorite_flags(&targets);
                            file_context_menu(ui, lang, can_paste, &e.path, &targets, fav, actions);
                        });
                    }
                    let _ = resp.on_hover_ui(|ui| {
                        ui.label(format_entry_info(e));
                    });
                });
                if clicked {
                    self.list_seen = row;
                    if !self.reading() && self.loading.is_none() {
                        let path = e.path.clone();
                        self.select_single(Some(entry_index));
                        self.scroll_to_selected = true;
                        if double_clicked {
                            actions.push(UiAction::Open(path));
                        }
                    } else {
                        actions.push(UiAction::Open(e.path.clone()));
                    }
                }
            }
        });
    }

    /// 目前開啟的壓縮檔裡的檔案
    fn archive_list_ui(&mut self, ui: &mut egui::Ui, actions: &mut Vec<UiAction>) {
        let n = self.book_len();
        let query = self.search_query.trim().to_lowercase();
        // 結果用 Arc 共用並快取：沒有換書、沒有改搜尋字就直接沿用，不必每一幀重算或複製
        let book_id = self.page_gen.load(SeqCst);
        let cached = match &self.archive_filter {
            Some((q, g, v))
                if *g == book_id && *q == query && (!query.is_empty() || v.len() == n) =>
            {
                Some(Arc::clone(v))
            }
            _ => None,
        };
        let filtered: Arc<Vec<usize>> = match cached {
            Some(v) => v,
            None => {
                let found: Vec<usize> = if query.is_empty() {
                    (0..n).collect()
                } else {
                    match self.book.as_ref() {
                        Some(b) => (0..n)
                            .filter(|&i| b.name(i).to_lowercase().contains(&query))
                            .collect(),
                        None => Vec::new(),
                    }
                };
                let shared = Arc::new(found);
                self.archive_filter = Some((query.clone(), book_id, Arc::clone(&shared)));
                shared
            }
        };
        let total = filtered.len() + 1; // 第 0 列是「..」
        let row_h = ui.text_style_height(&egui::TextStyle::Body) + ui.spacing().item_spacing.y;
        let visible_page_row = filtered.iter().position(|&i| i == self.page).map(|i| i + 1);
        let mut area = egui::ScrollArea::both().auto_shrink([false, false]);
        if let Some(page_row) = visible_page_row.filter(|r| self.list_seen != *r) {
            area = area.vertical_scroll_offset(
                (page_row as f32 * row_h - ui.available_height() / 2.0).max(0.0),
            );
            self.list_seen = page_row;
        }

        area.show_rows(ui, row_h, total, |ui, range| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            for row in range {
                if row == 0 {
                    let mut clicked = false;
                    ui.horizontal(|ui| {
                        Self::file_type_icon(ui, EntryKind::Folder);
                        clicked = ui
                            .selectable_label(
                                false,
                                format!(".. ({})", tr(self.state.language, "關閉，回到縮圖")),
                            )
                            .clicked();
                    });
                    if clicked {
                        actions.push(UiAction::CloseBook);
                    }
                    continue;
                }
                let i = filtered[row - 1];
                let full = self.book.as_ref().map(|b| b.name(i)).unwrap_or_default();
                let short = full.rsplit(['/', '\\']).next().unwrap_or(&full).to_string();
                let mut clicked = false;
                ui.horizontal(|ui| {
                    Self::file_type_icon(ui, EntryKind::Image);
                    let resp = ui.selectable_label(i == self.page, display_name(&short));
                    clicked = resp.clicked();
                    let _ = resp.on_hover_text(display_name(&full));
                });
                if clicked {
                    self.list_seen = i;
                    actions.push(UiAction::GotoPage(i));
                }
            }
        });
    }
}

struct PagePaintOptions {
    scale: f32,
    cover_blank: bool,
    first_page_right: bool,
    magnifier: bool,
    /// 放大鏡倍率（相對於畫面上的大小）與正方形邊長
    magnifier_zoom: f32,
    magnifier_size: f32,
    pointer: Option<egui::Pos2>,
}

fn paint_pages(
    painter: &egui::Painter,
    area: egui::Rect,
    pages: &[(PageTexture, egui::Vec2)],
    options: PagePaintOptions,
) {
    let PagePaintOptions {
        scale: s,
        cover_blank,
        first_page_right,
        magnifier,
        magnifier_zoom,
        magnifier_size,
        pointer,
    } = options;
    let content_w: f32 = pages.iter().map(|(_, sz)| sz.x * s).sum();
    let blank_w = if cover_blank {
        pages.first().map(|(_, size)| size.x * s).unwrap_or(0.0)
    } else {
        0.0
    };
    let total_w = content_w + blank_w;
    let mut x = area.center().x - total_w / 2.0;

    if cover_blank && first_page_right {
        if let Some((_, size)) = pages.first() {
            let blank_h = size.y * s;
            let blank = egui::Rect::from_min_size(
                egui::pos2(x, area.center().y - blank_h / 2.0),
                egui::vec2(blank_w, blank_h),
            );
            painter.rect_filled(blank, 0.0, egui::Color32::WHITE);
        }
        x += blank_w;
    }

    for (texture, size) in pages {
        let sz = *size * s;
        let y = area.center().y - sz.y / 2.0;
        let rect = egui::Rect::from_min_size(egui::pos2(x, y), sz);
        let whole = egui::Rect::from_min_size(egui::Pos2::ZERO, texture.size);
        paint_texture_region(painter, texture, whole, rect);
        if magnifier {
            if let Some(pos) = pointer.filter(|p| rect.contains(*p)) {
                let lens_size = egui::vec2(magnifier_size, magnifier_size);
                let lens = egui::Rect::from_min_size(pos + egui::vec2(18.0, 18.0), lens_size)
                    .intersect(area);
                let factor = magnifier_zoom;

                let uw = (lens.width() / (rect.width() * factor)).min(1.0);
                let vh = (lens.height() / (rect.height() * factor)).min(1.0);
                let u = ((pos.x - rect.left()) / rect.width() - uw * 0.5).clamp(0.0, 1.0 - uw);
                let v = ((pos.y - rect.top()) / rect.height() - vh * 0.5).clamp(0.0, 1.0 - vh);
                // 放大的範圍換成整張圖的像素座標，長條圖跨越多張貼圖時也能正確拼出來
                let crop = egui::Rect::from_min_size(
                    egui::pos2(u * texture.size.x, v * texture.size.y),
                    egui::vec2(uw * texture.size.x, vh * texture.size.y),
                );
                paint_texture_region(painter, texture, crop, lens);
                painter.rect_stroke(
                    lens,
                    2.0,
                    egui::Stroke::new(2.0_f32, egui::Color32::from_rgb(50, 130, 255)),
                );
            }
        }
        x += sz.x;
    }

    if cover_blank && !first_page_right {
        if let Some((_, size)) = pages.first() {
            let blank_h = size.y * s;
            let blank = egui::Rect::from_min_size(
                egui::pos2(x, area.center().y - blank_h / 2.0),
                egui::vec2(blank_w, blank_h),
            );
            painter.rect_filled(blank, 0.0, egui::Color32::WHITE);
        }
    }
}

impl eframe::App for App {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // 放大鏡設定拖動時只更新記憶體裡的值，離開時一併寫入
        self.state.save();

        // 設定是在背景執行緒寫入的，離開前要等它寫完
        flush_state_writes();
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_drive_roots(ctx);
        self.poll_browse_scan();
        self.poll_loading(ctx);
        self.poll_thumbs(ctx);
        self.poll_pages(ctx);
        self.apply_filter_change(ctx);
        self.update_tree_follow();

        // ── 拖放開啟 ──
        if let Some(p) = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone())) {
            self.open_path(p);
        }

        let sort_before = self.sort;
        let preferences_before = (self.spread, self.rtl, self.cover_alone, self.fit, self.sort);
        let browsing = !self.reading() && self.loading.is_none();

        // ── 鍵盤 ──
        // 正在搜尋框 / 間隔輸入框打字時，字母、空白、Backspace、←/→ 等按鍵留給文字輸入
        let typing_in_text = ctx.memory(|m| {
            m.has_focus(egui::Id::new(SEARCH_BOX_ID)) || m.has_focus(egui::Id::new(INTERVAL_BOX_ID))
        });
        // 刪除確認視窗開著的時候，其他快速鍵都先停用（按 Esc 由視窗自己處理）
        let dialog_open = self.pending_delete.is_some();
        let key = |k: egui::Key| {
            !dialog_open
                && (!typing_in_text || shortcut_allowed_while_typing(k))
                && ctx.input(|i| i.key_pressed(k))
        };
        // 單純的方向鍵（沒有按 Ctrl / Cmd）：Ctrl+← / → 是「切換上一個 / 下一個」，不能同時翻頁或快退
        let plain_key = |k: egui::Key| {
            !dialog_open
                && (!typing_in_text || shortcut_allowed_while_typing(k))
                && ctx.input(|i| i.key_pressed(k) && !(i.modifiers.ctrl || i.modifiers.command))
        };
        // Ctrl+←：上一個檔案 / 資料夾 / 影片；Ctrl+→：下一個。
        // macOS 上也接受 Cmd（Ctrl+←/→ 預設會被系統拿去切換桌面空間）。
        // 只在按下的瞬間觸發，按住不放（自動重複）不會連續跳過好幾個。
        // 正在打字時，Ctrl+←/→ 是游標移動，不要拿來切換。
        let ctrl_nav: Option<u8> = if typing_in_text || dialog_open || self.loading.is_some() {
            None
        } else {
            ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Key {
                        key: k,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } if modifiers.ctrl || modifiers.command => match k {
                        egui::Key::ArrowLeft => Some(0),
                        egui::Key::ArrowRight => Some(3),
                        _ => None,
                    },
                    _ => None,
                })
            })
        };
        let mut want_open_file = ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::O));
        let mut want_open_dir = false;
        let mut toggle_fullscreen = key(egui::Key::F11);
        let mut close_requested = false;
        let mut want_refresh = key(egui::Key::F5);
        let mut toggle_magnifier = false;

        if key(egui::Key::Escape) {
            if self.fullscreen {
                toggle_fullscreen = true;
            } else if self.reading() || self.loading.is_some() {
                close_requested = true;
            }
        }

        // Ctrl+Shift+加減號（macOS 為 Cmd）：縮放整個介面
        self.handle_ui_zoom_keys(ctx);

        // Ctrl+0（macOS 為 Cmd+0）：閱讀畫面回到預設大小；預覽模式的縮圖回到預設大小
        if !dialog_open
            && !typing_in_text
            && ctx.input(|i| {
                (i.modifiers.command || i.modifiers.ctrl) && i.key_pressed(egui::Key::Num0)
            })
        {
            if browsing {
                self.thumb_size = THUMB_SIZE_DEFAULT;
            } else if self.document.is_some() {
                self.set_document_zoom(100);
            } else {
                self.reader_zoom = 100;
                self.reader_scroll_target = Some(egui::Vec2::ZERO);
            }
        }

        // 在我的最愛面板以外的地方按下滑鼠，面板就失去焦點（面板沒顯示時也一樣）
        let pressed_at = ctx.input(|i| {
            i.pointer
                .any_pressed()
                .then(|| i.pointer.press_origin())
                .flatten()
        });
        if self.favorites_rect.is_none()
            || pressed_at.is_some_and(|p| !self.favorites_rect.is_some_and(|r| r.contains(p)))
        {
            self.favorites_focus = None;
        }
        // 我的最愛面板有焦點時，Delete（macOS 為 Cmd+Backspace）只把項目從清單移除，絕不刪除檔案
        let favorite_delete = self.favorites_focus.is_some()
            && (key(egui::Key::Delete)
                || (cfg!(target_os = "macos")
                    && !dialog_open
                    && !typing_in_text
                    && ctx.input(|i| i.key_pressed(egui::Key::Backspace) && i.modifiers.command)));
        if favorite_delete {
            if let Some(path) = self.favorites_focus.take() {
                self.remove_favorites(&[path]);
            }
        }

        // Delete：閱讀模式刪除目前的圖片或影片（會先跳出確認視窗）
        if key(egui::Key::Delete) && !browsing && self.loading.is_none() && !favorite_delete {
            self.request_reading_delete();
        }

        // 預覽模式的檔案快速鍵：Delete 刪除、Ctrl+X 剪下、Ctrl+C 複製、Ctrl+V 貼上（macOS 用 Cmd）。
        // Ctrl／Cmd 加 C、X、V 在 egui 裡不會變成一般按鍵，而是 Copy／Cut／Paste 事件。
        if browsing && !typing_in_text && !dialog_open {
            let (copy_event, cut_event, paste_text) = ctx.input(|i| {
                let mut copy_event = false;
                let mut cut_event = false;
                let mut paste_text: Option<String> = None;
                for event in &i.events {
                    match event {
                        egui::Event::Copy => copy_event = true,
                        egui::Event::Cut => cut_event = true,
                        egui::Event::Paste(text) => paste_text = Some(text.clone()),
                        _ => {}
                    }
                }
                (copy_event, cut_event, paste_text)
            });
            // macOS 的 Delete 鍵其實是 Backspace，「移到垃圾桶」的慣用快速鍵是 Cmd+Backspace
            let mac_delete = cfg!(target_os = "macos")
                && ctx.input(|i| i.key_pressed(egui::Key::Backspace) && i.modifiers.command);
            if (key(egui::Key::Delete) || mac_delete) && !favorite_delete {
                self.request_delete(self.selected_paths(), false);
            }
            if cut_event {
                self.clip_paths(ctx, self.selected_paths(), ClipMode::Cut);
            }
            if copy_event {
                self.clip_paths(ctx, self.selected_paths(), ClipMode::Copy);
            }
            // Ctrl+A（macOS 為 Cmd+A）：全選
            if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::A))
                && !self.entries.is_empty()
            {
                self.selection = (0..self.entries.len()).collect();
                if self.selected_thumb.is_none() {
                    self.selected_thumb = Some(0);
                    self.select_anchor = Some(0);
                }
            }
            // 只有在剪貼簿文字就是我們放進去的那一份時才貼上，避免使用者在別處複製了文字之後誤貼
            if let Some(text) = paste_text {
                if self.clipboard_matches(&text) {
                    self.paste_clipboard();
                }
            }
        }

        // Backspace：正在看圖 / 壓縮檔 / 資料夾 → 關閉並回到縮圖；
        // 已經在縮圖瀏覽 → 回到上一層資料夾
        let mut go_up = false;
        // macOS 的 Cmd+Backspace 是「移到垃圾桶」，上面已經處理過，這裡不要再當成「上一層」
        let plain_backspace = !ctx.input(|i| i.modifiers.command);
        if key(egui::Key::Backspace) && plain_backspace {
            if self.reading() || self.loading.is_some() {
                close_requested = true;
            } else if browsing {
                go_up = true;
            }
        }

        // 縮圖瀏覽：方向鍵移動選取、Enter 開啟
        let mut open_selected: Option<PathBuf> = None;
        if browsing && !self.entries.is_empty() {
            let n = self.entries.len();
            let cols = self.thumb_cols.max(1);
            let before = self.selected_thumb;
            let mut sel = before;
            if plain_key(egui::Key::ArrowRight) {
                sel = Some(sel.map(|c| (c + 1).min(n - 1)).unwrap_or(0));
            }
            if plain_key(egui::Key::ArrowLeft) {
                sel = Some(sel.map(|c| c.saturating_sub(1)).unwrap_or(0));
            }
            if key(egui::Key::ArrowDown) {
                sel = Some(
                    sel.map(|c| {
                        if c + cols < n {
                            c + cols
                        } else if c / cols < (n - 1) / cols {
                            n - 1 // 下一排不滿時，跳到最後一個
                        } else {
                            c
                        }
                    })
                    .unwrap_or(0),
                );
            }
            if key(egui::Key::ArrowUp) {
                sel = Some(
                    sel.map(|c| if c >= cols { c - cols } else { c })
                        .unwrap_or(0),
                );
            }
            if key(egui::Key::Home) {
                sel = Some(0);
            }
            if key(egui::Key::End) {
                sel = Some(n - 1);
            }
            if sel != before {
                // Shift+方向鍵：從起點到新位置整段選取；沒按 Shift 就只選新位置那一個
                match (sel, ctx.input(|i| i.modifiers.shift)) {
                    (Some(to), true) => {
                        let anchor = self.select_anchor.or(before).unwrap_or(to);
                        self.select_range(anchor, to);
                    }
                    _ => self.select_single(sel),
                }
                self.scroll_to_selected = true;
            }
            if key(egui::Key::Enter) {
                if let Some(e) = self.selected_thumb.and_then(|i| self.entries.get(i)) {
                    open_selected = Some(e.path.clone());
                }
            }
        }

        if self.video_player.is_some() {
            // [video-safety] I：顯示影片資訊（診斷用）
            if key(egui::Key::I) {
                if let Some(path) = self.book_path.clone() {
                    let text =
                        probe_video_info(&path).unwrap_or_else(|| "讀不到影片資訊".to_string());
                    eprintln!("影片資訊：{text}");
                    self.notice = Some((format!("影片資訊：{text}"), Instant::now()));
                }
            }
            if key(egui::Key::Space) {
                self.toggle_video_playback();
                // 把這次空白鍵「吃掉」：剛點過的按鈕（已取得焦點）不會再被空白鍵多按一次，
                // 否則會變成「暫停→又繼續」而看起來完全沒反應。
                ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space));
            }
            let ctrl_down = ctx.input(|i| i.modifiers.ctrl || i.modifiers.command);
            let seek_ok = !ctrl_down && !typing_in_text;
            let left_down = seek_ok && ctx.input(|i| i.key_down(egui::Key::ArrowLeft));
            let right_down = seek_ok && ctx.input(|i| i.key_down(egui::Key::ArrowRight));
            let seek_key = if left_down {
                Some(egui::Key::ArrowLeft)
            } else if right_down {
                Some(egui::Key::ArrowRight)
            } else {
                None
            };
            if let Some(seek_key) = seek_key {
                let now = Instant::now();
                let pressed = key(seek_key);
                let repeat = self
                    .video_seek_repeat
                    .is_some_and(|(k, due)| k == seek_key && now >= due);
                if pressed || repeat {
                    let backward = seek_key == egui::Key::ArrowLeft;
                    // 輕按一下一律精準 seek；按住快速倒退時改用近似 seek（只跳關鍵幀，
                    // 否則每一步都要從關鍵幀重新解碼到目標），放開後再精準對位。
                    // 按住快進則因為解碼器已在附近，直接往前解碼就很快，維持精準 seek。
                    self.seek_video_by(if backward { -1000 } else { 1000 }, repeat && backward);
                    self.video_seek_repeat = Some((seek_key, now + Duration::from_millis(110)));
                }
            } else {
                self.video_seek_repeat = None;
                self.finish_video_hold_seek();
            }
            if key(egui::Key::ArrowUp) {
                self.adjust_video_volume(0.05);
            }
            if key(egui::Key::ArrowDown) {
                self.adjust_video_volume(-0.05);
            }
        } else if let Some(view) = self.document.as_mut() {
            if key(egui::Key::ArrowDown) {
                view.scroll_lines(3.0);
            }
            if key(egui::Key::ArrowUp) {
                view.scroll_lines(-3.0);
            }
            if plain_key(egui::Key::ArrowRight) || key(egui::Key::PageDown) || key(egui::Key::Space)
            {
                view.scroll_page(true);
                // 剛點過的按鈕還有焦點時，空白鍵不要再按它一次
                ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space));
            }
            if plain_key(egui::Key::ArrowLeft) || key(egui::Key::PageUp) {
                view.scroll_page(false);
            }
            if key(egui::Key::Home) {
                view.go_to_start();
            }
            if key(egui::Key::End) {
                view.go_to_end();
            }
        } else if self.book.is_some() {
            // 方向鍵固定：→ 下一頁、← 上一頁（和閱讀方向設定無關）
            if plain_key(egui::Key::ArrowRight) || key(egui::Key::Space) {
                self.go_next(ctx);
            }
            if plain_key(egui::Key::ArrowLeft) {
                self.go_prev(ctx);
            }
            if key(egui::Key::PageDown) {
                self.jump_pages(true, 10);
            }
            if key(egui::Key::PageUp) {
                self.jump_pages(false, 10);
            }
            if key(egui::Key::Home) {
                self.go_first();
            }
            if key(egui::Key::End) {
                self.go_last();
            }
            // P：播放 / 暫停 / 繼續；Ctrl（Mac 也可用 Cmd）+P：反向播放 / 暫停 / 繼續
            if key(egui::Key::P) {
                let reverse = ctx.input(|i| i.modifiers.ctrl || i.modifiers.command);
                self.playback_toggle(reverse);
            }
            if key(egui::Key::S) {
                self.spread = !self.spread;
            }
            if key(egui::Key::R) {
                self.rtl = !self.rtl;
            }
            // C：只在雙頁模式的第一組（第一張圖片）切換封面單獨顯示。
            // visible_pages() 會將 self.page 正規化為目前組的起始索引。
            if key(egui::Key::C) && self.spread && self.page == 0 {
                self.cover_alone = !self.cover_alone;
            }
            if key(egui::Key::Num1) {
                self.fit = Fit::Window;
            }
            if key(egui::Key::Num2) {
                self.fit = Fit::Width;
            }
            if key(egui::Key::Num3) {
                self.fit = Fit::Original;
            }
        }

        // ── 準備目前要顯示的頁面 ──
        self.view_page.store(self.page, SeqCst);
        let vis = self.visible_pages(ctx);
        // 預先讀取後面 2 頁與前面 1 頁（背景解碼），翻頁時就不用等。
        // 快取用量已經偏高（超過預算的 60%）時不預先讀取，避免「剛丟掉又重新解碼」來回打轉。
        if let (Some(&first), Some(&last)) = (vis.first(), vis.last()) {
            if self.cache_bytes() < MAX_CACHE_BYTES / 5 * 3 {
                let len = self.book_len();
                for i in (last + 1)..(last + 3).min(len) {
                    self.request_page(i);
                }
                if first > 0 {
                    self.request_page(first - 1);
                }
            }
        }
        {
            let p = self.page;
            self.cache.retain(|k, _| k.abs_diff(p) <= CACHE_RADIUS);
            // 再依記憶體預算修剪：離目前頁面最遠的先丟（目前這一組與前後各一頁一定保留）
            let mut total = self.cache_bytes();
            while total > MAX_CACHE_BYTES {
                let victim = self
                    .cache
                    .iter()
                    .filter(|(k, s)| k.abs_diff(p) > 1 && matches!(s, Slot::Ready(_)))
                    .max_by_key(|(k, _)| k.abs_diff(p))
                    .map(|(k, _)| *k);
                let Some(k) = victim else { break };
                if let Some(Slot::Ready(img)) = self.cache.remove(&k) {
                    total = total.saturating_sub(img.bytes);
                }
            }
        }

        // 雙頁時，由右至左排列＝先看的頁在右邊
        let order: Vec<usize> = if self.rtl {
            vis.iter().rev().copied().collect()
        } else {
            vis.clone()
        };
        let mut imgs: Vec<(PageTexture, egui::Vec2)> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        // 換頁時，GIF 動畫從頭開始播
        if self.page != self.anim_page {
            self.anim_page = self.page;
            self.anim_start = Instant::now();
            self.anim_started = false;
            if matches!(self.playback, Playback::Forward | Playback::Reverse) {
                self.playback_due = None;
            }
        }
        let visible_ready = order
            .iter()
            .all(|i| matches!(self.cache.get(i), Some(Slot::Ready(_))));
        if visible_ready && !self.anim_started {
            self.anim_start = Instant::now();
            self.anim_started = true;
        }
        let mut repaint_in: Option<Duration> = None;
        let mut pending = false;
        for i in &order {
            match self.cache.get(i) {
                Some(Slot::Ready(p)) => {
                    let looping = !matches!(self.playback, Playback::Forward | Playback::Reverse);
                    let (tex, next) = p.frame_at(self.anim_start.elapsed(), looping);
                    imgs.push((tex.clone(), tex.size));
                    if let Some(d) = next {
                        repaint_in = Some(match repaint_in {
                            Some(x) if x < d => x,
                            _ => d,
                        });
                    }
                }
                Some(Slot::Failed(e)) => errors.push(localize_message(
                    self.state.language,
                    &format!("第 {} 頁讀取失敗：{}", i + 1, e),
                )),
                Some(Slot::Pending) | None => pending = true,
            }
        }
        if let Some(d) = repaint_in {
            ctx.request_repaint_after(d.max(Duration::from_millis(5)));
        }
        if !errors.is_empty() {
            // 顯示著讀取失敗的頁面：稍後再看一次，讓自動重試有機會執行
            ctx.request_repaint_after(Duration::from_millis(2100));
        }
        // 還有頁面在背景解碼：先繼續顯示上一個畫面，避免空白或閃爍
        if pending && errors.is_empty() {
            imgs = self.last_view.clone();
        } else if errors.is_empty() && !imgs.is_empty() {
            let elapsed = self.anim_start.elapsed();
            self.last_view = order
                .iter()
                .filter_map(|i| match self.cache.get(i) {
                    Some(Slot::Ready(p)) => {
                        let looping =
                            !matches!(self.playback, Playback::Forward | Playback::Reverse);
                        let (tex, _) = p.frame_at(elapsed, looping);
                        Some((tex.clone(), tex.size))
                    }
                    _ => None,
                })
                .collect();
        }

        // ── 視窗標題 ──
        let title = match (&self.book_path, browsing) {
            (Some(p), _) => format!(
                "{} - RY MangaReader",
                p.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            ),
            _ => "RY MangaReader".to_string(),
        };
        if title != self.last_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }

        // ── 狀態列文字 ──
        let len = self.book_len();
        let mut status_text = if let Some(book) = &self.book {
            let label = vis
                .iter()
                .map(|i| (i + 1).to_string())
                .collect::<Vec<_>>()
                .join("-");
            let name = vis.first().map(|&i| book.name(i)).unwrap_or_default();
            if self.status.is_empty() {
                format!("{label} / {len}　{name}")
            } else {
                format!(
                    "{}　（{label} / {len}）",
                    localize_message(self.state.language, &self.status)
                )
            }
        } else if let Some(player) = &self.video_player {
            let playback = format!(
                "{}　{} / {}",
                self.book_path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default(),
                format_video_time(player.elapsed_ms()),
                format_video_time(player.duration_ms)
            );
            if self.status.is_empty() {
                playback
            } else {
                format!(
                    "{playback}　{}",
                    localize_message(self.state.language, &self.status)
                )
            }
        } else if let Some(view) = &self.document {
            let name = view.path.file_name().unwrap_or_default().to_string_lossy();
            let progress = format!("{:.0}%　{}", view.progress() * 100.0, display_name(&name));
            if self.status.is_empty() {
                progress
            } else {
                format!(
                    "{progress}　{}",
                    localize_message(self.state.language, &self.status)
                )
            }
        } else if !self.status.is_empty() {
            localize_message(self.state.language, &self.status)
        } else if browsing {
            format!(
                "{} {}",
                self.entries.len(),
                tr(self.state.language, "個項目")
            )
        } else {
            String::new()
        };
        if let Some(l) = &self.loading {
            let filename = l
                .path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let is_pdf = l
                .path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
            let is_document = path_has_document_ext(&l.path);
            status_text = if is_document {
                match self.state.language {
                    Language::TraditionalChinese => format!("正在載入 {filename}…"),
                    Language::SimplifiedChinese => format!("正在加载 {filename}…"),
                    Language::English => format!("Loading {filename}…"),
                    Language::Japanese => format!("{filename} を読み込み中…"),
                }
            } else if is_pdf {
                match self.state.language {
                    Language::TraditionalChinese => format!("正在載入 PDF {filename}…"),
                    Language::SimplifiedChinese => format!("正在載入 PDF {filename}…"),
                    Language::English => format!("Loading PDF {filename}…"),
                    Language::Japanese => format!("PDF {filename} を読み込み中…"),
                }
            } else {
                match self.state.language {
                    Language::TraditionalChinese => {
                        format!("正在解壓縮 {filename}… 已處理 {} 張圖片", l.count)
                    }
                    Language::SimplifiedChinese => {
                        format!("正在解压 {filename}… 已处理 {} 张图片", l.count)
                    }
                    Language::English => {
                        format!("Extracting {filename}… {} images processed", l.count)
                    }
                    Language::Japanese => {
                        format!("{filename} を展開中… {} 枚の画像を処理しました", l.count)
                    }
                }
            };
        }

        // 暫時性的提示（例如「沒有下一個了」），顯示 2.5 秒
        let notice_text = match &self.notice {
            Some((m, t)) if t.elapsed() < Duration::from_millis(2500) => {
                ctx.request_repaint_after(Duration::from_millis(500));
                Some(m.clone())
            }
            _ => None,
        };
        if notice_text.is_none() {
            self.notice = None;
        }
        if let Some(m) = notice_text {
            status_text = localize_message(self.state.language, &m);
        }

        let mut new_page: Option<usize> = None;
        let mut new_encoding: Option<Option<&'static str>> = None;
        let mut jump: Option<u8> = None; // 0 上一個檔案 / 1 上一頁 / 2 下一頁 / 3 下一個檔案
                                         // Ctrl（或 Cmd）+ ←/→：等同按下底部的 |< / >| 按鈕
                                         // （影片 → 同資料夾的上一部 / 下一部；縮圖瀏覽 → 上一個 / 下一個資料夾；其他 → 上一個 / 下一個檔案或資料夾）
        if self.reading() || browsing {
            jump = ctrl_nav;
        }
        let mut actions: Vec<UiAction> = Vec::new();
        let language_before_menu = self.state.language;
        let theme_before_menu = self.state.theme;
        let lang = self.state.language;

        if !self.fullscreen {
            // ── 選單列 ──
            egui::TopBottomPanel::top("menu").show(ctx, |ui| {
                egui::menu::bar(ui, |ui| {
                    ui.menu_button(tr(lang, "檔案"), |ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        ui.set_min_width(260.0);
                        if ui.button(tr(lang, "開啟檔案…  (Ctrl+O)")).clicked() {
                            want_open_file = true;
                            ui.close_menu();
                        }
                        if ui.button(tr(lang, "開啟資料夾…")).clicked() {
                            want_open_dir = true;
                            ui.close_menu();
                        }
                        if ui.button(tr(lang, "重新整理  (F5)")).clicked() {
                            want_refresh = true;
                            ui.close_menu();
                        }
                        if ui.button(tr(lang, "刪除縮圖暫存檔")).clicked() {
                            self.about_stats = None;
                            let message = match self.thumbnail_disk_cache.clear() {
                                Ok(_) => "已清除縮圖暫存檔",
                                Err(_) => "清除縮圖暫存檔失敗",
                            };
                            self.notice = Some((message.to_string(), Instant::now()));
                            ui.close_menu();
                        }
                        if ui.button(tr(lang, "清除閱覽紀錄與上次位置")).clicked() {
                            self.state.clear_reading_history();
                            clear_tree_expansion_state(ctx, &self.tree_roots);
                            self.saved_page = match &self.document {
                                Some(view) => view.position(),
                                None => self.page,
                            };
                            self.notice =
                                Some(("已清除閱覽紀錄與上次位置".to_string(), Instant::now()));
                            ui.close_menu();
                        }
                        if ui.button(tr(lang, "關閉並回到縮圖  (Esc)")).clicked() {
                            close_requested = true;
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button(tr(lang, "離開")).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                    ui.menu_button(tr(lang, "檢視"), |ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        ui.set_min_width(190.0);
                        if ui
                            .checkbox(&mut self.show_sidebar, tr(lang, "顯示側邊欄"))
                            .changed()
                        {
                            self.state.show_sidebar = Some(self.show_sidebar);
                            self.state.save();
                        }
                        // 濾鏡面板放在側邊欄裡：打開濾鏡時順便把側邊欄打開
                        if ui
                            .checkbox(&mut self.show_filter, tr(lang, "濾鏡"))
                            .changed()
                        {
                            self.state.show_filter = Some(self.show_filter);
                            if self.show_filter && !self.show_sidebar {
                                self.show_sidebar = true;
                                self.state.show_sidebar = Some(true);
                            }
                            self.state.save();
                        }
                        if ui
                            .checkbox(&mut self.show_favorites, tr(lang, "我的最愛"))
                            .changed()
                        {
                            self.state.show_favorites = Some(self.show_favorites);
                            if self.show_favorites && !self.show_sidebar {
                                self.show_sidebar = true;
                                self.state.show_sidebar = Some(true);
                            }
                            self.state.save();
                        }
                        let mut follow = self.state.tree_follow.unwrap_or(true);
                        if ui
                            .checkbox(&mut follow, tr(lang, "樹狀資料夾跟隨目前位置"))
                            .changed()
                        {
                            self.state.tree_follow = Some(follow);
                            if follow {
                                self.tree_reveal =
                                    self.tree_location.clone().map(|l| (l, Instant::now()));
                            } else {
                                self.tree_reveal = None;
                            }
                            self.state.save();
                        }
                        ui.checkbox(&mut self.info_open, tr(lang, "圖片資訊"));
                        if ui.button(tr(lang, "放大鏡設定…")).clicked() {
                            self.magnifier_settings_open = true;
                            ui.close_menu();
                        }
                        ui.separator();
                        ui.checkbox(&mut self.spread, tr(lang, "雙頁並排  (S)"));
                        ui.checkbox(&mut self.cover_alone, tr(lang, "封面單獨顯示  (C)"));
                        ui.checkbox(&mut self.rtl, tr(lang, "雙頁由右至左排列  (R)"));
                        ui.separator();
                        blue_radio_value(ui, &mut self.fit, Fit::Window, tr(lang, "符合視窗  (1)"));
                        blue_radio_value(ui, &mut self.fit, Fit::Width, tr(lang, "符合寬度  (2)"));
                        blue_radio_value(
                            ui,
                            &mut self.fit,
                            Fit::Original,
                            tr(lang, "原始大小  (3)"),
                        );
                        ui.separator();
                        if ui.button(tr(lang, "全螢幕  (F11)")).clicked() {
                            toggle_fullscreen = true;
                            ui.close_menu();
                        }
                    });
                    ui.menu_button(tr(lang, "自動播放"), |ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        if ui.button(tr(lang, "播放")).clicked() {
                            self.start_playback(false);
                            ui.close_menu();
                        }
                        if ui.button(tr(lang, "逆向播放")).clicked() {
                            self.start_playback(true);
                            ui.close_menu();
                        }
                        if ui.button(tr(lang, "停止")).clicked() {
                            self.stop_playback();
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button(tr(lang, "播放設定…")).clicked() {
                            self.playback_interval_text =
                                format!("{}", self.playback_interval.as_secs_f32());
                            self.playback_settings_open = true;
                            ui.close_menu();
                        }
                    });
                    ui.menu_button(tr(lang, "排序"), |ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        ui.set_min_width(180.0);
                        blue_radio_value(ui, &mut self.sort.key, SortKey::Name, tr(lang, "依檔名"));
                        blue_radio_value(ui, &mut self.sort.key, SortKey::Type, tr(lang, "依類型"));
                        blue_radio_value(
                            ui,
                            &mut self.sort.key,
                            SortKey::Modified,
                            tr(lang, "依修改日期"),
                        );
                        blue_radio_value(
                            ui,
                            &mut self.sort.key,
                            SortKey::Size,
                            tr(lang, "依檔案大小"),
                        );
                        ui.separator();
                        blue_radio_value(ui, &mut self.sort.asc, true, tr(lang, "遞增"));
                        blue_radio_value(ui, &mut self.sort.asc, false, tr(lang, "遞減"));
                    });
                    ui.menu_button(tr(lang, "語言"), |ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        ui.set_min_width(140.0);
                        let names = lang.language_names();
                        blue_radio_value(
                            ui,
                            &mut self.state.language,
                            Language::TraditionalChinese,
                            names[0],
                        );
                        blue_radio_value(
                            ui,
                            &mut self.state.language,
                            Language::SimplifiedChinese,
                            names[1],
                        );
                        blue_radio_value(ui, &mut self.state.language, Language::English, names[2]);
                        blue_radio_value(
                            ui,
                            &mut self.state.language,
                            Language::Japanese,
                            names[3],
                        );
                    });
                    ui.menu_button(tr(lang, "佈景主題"), |ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        ui.set_min_width(120.0);
                        blue_radio_value(
                            ui,
                            &mut self.state.theme,
                            ThemeChoice::Light,
                            tr(lang, "淺色"),
                        );
                        blue_radio_value(
                            ui,
                            &mut self.state.theme,
                            ThemeChoice::Dark,
                            tr(lang, "深色"),
                        );
                        blue_radio_value(
                            ui,
                            &mut self.state.theme,
                            ThemeChoice::System,
                            tr(lang, "隨系統"),
                        );
                        ui.separator();
                        ui.menu_button(tr(lang, "調整介面大小"), |ui| {
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                            self.ui_zoom_menu(ui);
                        });
                    });
                    ui.menu_button(tr(lang, "說明"), |ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        if ui.button(tr(lang, "關於 RY MangaReader")).clicked() {
                            self.about_open = true;
                            ui.close_menu();
                        }
                    });
                });
            });
            if theme_before_menu != self.state.theme {
                apply_theme_choice(ctx, self.state.theme);
                self.state.save();
            } else if language_before_menu != self.state.language {
                set_name_encoding_hint(self.state.language);
                self.state.save();
            }

            if self.about_open {
                // 統計數字最多每秒更新一次，避免每一幀都掃描快取目錄。
                let stale = self
                    .about_stats
                    .map(|(t, ..)| t.elapsed() > Duration::from_secs(1))
                    .unwrap_or(true);
                if stale {
                    let cache_bytes = self.cache_usage_bytes();
                    let (count, bytes) = self.thumbnail_disk_cache.usage();
                    self.about_stats = Some((Instant::now(), cache_bytes, count, bytes));
                }
                ctx.request_repaint_after(Duration::from_secs(1));
                let (cache, count, bytes) = match self.about_stats {
                    Some((_, cache, count, bytes)) => (cache, count, bytes),
                    None => (0, 0, 0),
                };
                let (title, body) = self.state.language.about_text(
                    env!("CARGO_PKG_VERSION"),
                    format_cache_size(cache),
                    count,
                    format_cache_size(bytes),
                    self.thumbnail_disk_cache.directory.display().to_string(),
                );
                egui::Window::new(title)
                    .open(&mut self.about_open)
                    .collapsible(false)
                    .resizable(false)
                    .show(ctx, |ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        ui.label(body);
                    });
            }

            // ── 狀態列 / 翻頁按鈕 / 頁碼滑桿 ──
            egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if self.video_player.is_some() {
                        if ui
                            .button("|<")
                            .on_hover_text(tr(self.state.language, "上一部影片"))
                            .clicked()
                        {
                            jump = Some(0);
                        }
                        if ui
                            .button(">|")
                            .on_hover_text(tr(self.state.language, "下一部影片"))
                            .clicked()
                        {
                            jump = Some(3);
                        }
                    } else if let Some(view) = self.document.as_mut() {
                        if ui
                            .button("|<")
                            .on_hover_text(tr(self.state.language, "上一份文件"))
                            .clicked()
                        {
                            jump = Some(0);
                        }
                        if ui.button("<").clicked() {
                            view.scroll_page(false);
                        }
                        if ui.button(">").clicked() {
                            view.scroll_page(true);
                        }
                        if ui
                            .button(">|")
                            .on_hover_text(tr(self.state.language, "下一份文件"))
                            .clicked()
                        {
                            jump = Some(3);
                        }
                    } else if self.book.is_some() {
                        if ui
                            .button("|<")
                            .on_hover_text(tr(self.state.language, "上一個檔案 / 資料夾"))
                            .clicked()
                        {
                            jump = Some(0);
                        }
                        if ui.button("<").clicked() {
                            jump = Some(1);
                        }
                        if ui.button(">").clicked() {
                            jump = Some(2);
                        }
                        if ui
                            .button(">|")
                            .on_hover_text(tr(self.state.language, "下一個檔案 / 資料夾"))
                            .clicked()
                        {
                            jump = Some(3);
                        }
                    } else if browsing {
                        if ui
                            .button("|<")
                            .on_hover_text(tr(self.state.language, "上一個資料夾"))
                            .clicked()
                        {
                            jump = Some(0);
                        }
                        if ui
                            .button(">|")
                            .on_hover_text(tr(self.state.language, "下一個資料夾"))
                            .clicked()
                        {
                            jump = Some(3);
                        }
                    }
                    if let Some(player) = self.video_player.as_mut() {
                        if player.duration_ms > 0 {
                            let duration = player.duration_ms as f32;
                            let mut fraction =
                                (player.elapsed_ms() as f32 / duration).clamp(0.0, 1.0);
                            let width = ui.available_size_before_wrap().x.min(240.0);
                            let response = ui.add_sized(
                                egui::vec2(width, 18.0),
                                egui::Slider::new(&mut fraction, 0.0..=1.0).show_value(false),
                            );
                            if response.changed() {
                                player.seek(fraction);
                            }
                            ui.label(format!(
                                "{} / {}",
                                format_video_time(player.elapsed_ms()),
                                format_video_time(player.duration_ms)
                            ));
                        }
                        let mut volume = player.options.audio_volume.get().clamp(0.0, 1.0);
                        ui.label(tr(self.state.language, "音量"));
                        let volume_response = ui.add_sized(
                            egui::vec2(100.0, 18.0),
                            egui::Slider::new(&mut volume, 0.0_f32..=1.0_f32).show_value(false),
                        );
                        if volume_response.changed() {
                            player.options.set_audio_volume(volume);
                        }
                        ui.label(format!("{:.0}%", volume * 100.0));
                    } else if let Some(view) = self.document.as_mut() {
                        let mut fraction = view.progress();
                        ui.spacing_mut().slider_width = 240.0;
                        let slider = egui::Slider::new(&mut fraction, 0.0_f32..=1.0_f32);
                        if ui.add(slider.show_value(false)).changed() {
                            view.seek(fraction);
                        }
                        if let Some(encoding) = view.doc.encoding {
                            let auto = tr(self.state.language, "自動偵測");
                            let label = tr(self.state.language, "編碼");
                            let selected = if view.forced_encoding.is_some() {
                                format!("{label}: {encoding}")
                            } else {
                                format!("{label}: {encoding} ({auto})")
                            };
                            let mut choice = view.forced_encoding;
                            egui::ComboBox::from_id_salt("document-encoding")
                                .selected_text(selected)
                                .width(210.0)
                                .height(420.0)
                                .show_ui(ui, |ui| {
                                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                                    ui.selectable_value(&mut choice, None, auto);
                                    for (name, value) in document::ENCODING_CHOICES {
                                        ui.selectable_value(&mut choice, Some(*value), *name);
                                    }
                                });
                            if choice != view.forced_encoding {
                                new_encoding = Some(choice);
                            }
                        }
                    } else if len > 1 {
                        let mut slider_page = self.page + 1;
                        ui.spacing_mut().slider_width = 240.0;
                        let resp =
                            ui.add(egui::Slider::new(&mut slider_page, 1..=len).show_value(false));
                        if resp.changed() {
                            new_page = Some(slider_page - 1);
                        }
                    }
                    // 放大鏡與播放對文字文件沒有意義
                    if self.document.is_none() {
                        if ui
                            .selectable_label(self.magnifier_active, "🔍")
                            .on_hover_text(tr(self.state.language, "切換局部放大鏡（中鍵）"))
                            .clicked()
                        {
                            self.magnifier_active = !self.magnifier_active;
                        }
                        let play_label = if let Some(player) = &self.video_player {
                            if player.player_state.get() == egui_video::PlayerState::Playing {
                                format!("⏸ {}", tr(self.state.language, "暫停"))
                            } else {
                                format!("▶ {}", tr(self.state.language, "繼續"))
                            }
                        } else {
                            match self.playback {
                                Playback::Forward | Playback::Reverse => {
                                    format!("⏸ {}", tr(self.state.language, "暫停"))
                                }
                                Playback::PausedForward | Playback::PausedReverse => {
                                    format!("▶ {}", tr(self.state.language, "繼續"))
                                }
                                Playback::Stopped => {
                                    format!("▶ {}", tr(self.state.language, "播放"))
                                }
                            }
                        };
                        if ui.button(play_label).clicked() {
                            if self.video_player.is_some() {
                                self.toggle_video_playback();
                            } else {
                                self.playback_button();
                            }
                        }
                    }
                    // 縮放比例：閱讀圖片時是畫面的縮放，預覽模式是縮圖大小（預設大小為 100%）
                    let zoom_percent = if self.book.is_some() && self.video_player.is_none() {
                        Some(self.reader_zoom)
                    } else if self.document.is_some() {
                        Some(self.document_zoom())
                    } else if browsing {
                        Some((self.thumb_size / THUMB_SIZE_DEFAULT * 100.0).round() as u32)
                    } else {
                        None
                    };
                    if let Some(percent) = zoom_percent {
                        ui.label(format!("{percent}%")).on_hover_text(tr(
                            self.state.language,
                            "縮放比例（Ctrl+滾輪調整，Ctrl+0 還原）",
                        ));
                    }
                    ui.label(&status_text);
                });
            });

            if self.magnifier_settings_open {
                self.magnifier_settings_window(ctx);
            }
            if self.info_open {
                self.image_info_window(ctx);
            }

            if self.playback_settings_open {
                egui::Window::new(tr(self.state.language, "自動播放設定"))
                    .collapsible(false)
                    .resizable(false)
                    .show(ctx, |ui| {
                        ui.label(tr(self.state.language, "每張圖片切換間隔（秒）"));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.playback_interval_text)
                                .id(egui::Id::new(INTERVAL_BOX_ID)),
                        );
                        if let Some(error) = &self.playback_error {
                            ui.colored_label(
                                egui::Color32::LIGHT_RED,
                                localize_message(self.state.language, error),
                            );
                        }
                        ui.horizontal(|ui| {
                            if ui.button(tr(self.state.language, "套用")).clicked() {
                                match self.playback_interval_text.trim().parse::<f64>() {
                                    Ok(v) if v.is_finite() && (0.05..=3600.0).contains(&v) => {
                                        self.playback_interval = Duration::from_secs_f64(v);
                                        self.playback_error = None;
                                        if matches!(
                                            self.playback,
                                            Playback::Forward | Playback::Reverse
                                        ) {
                                            self.playback_due = None;
                                        }
                                        self.playback_settings_open = false;
                                    }
                                    _ => {
                                        self.playback_error =
                                            Some("請輸入 0.05 到 3600 秒的數字".to_string())
                                    }
                                }
                            }
                            if ui.button(tr(self.state.language, "取消")).clicked() {
                                self.playback_settings_open = false;
                                self.playback_error = None;
                            }
                        });
                    });
            }

            // 面板這一幀有畫出來才會重新記錄範圍
            self.favorites_rect = None;
            // ── 左側：資料夾樹 + 檔案清單 ──
            if self.show_sidebar {
                let mut save_tree_height = false;
                egui::SidePanel::left("browser")
                    .resizable(true)
                    .default_width(300.0)
                    .min_width(180.0)
                    .max_width(640.0)
                    .show(ctx, |ui| {
                        let total = ui.available_height();
                        // 我的最愛面板（標題 + 內容 + 分隔線）佔用的高度，樹狀資料夾要讓出來
                        let favorites_height = self
                            .state
                            .favorites_height
                            .unwrap_or(FAVORITES_DEFAULT_HEIGHT)
                            .clamp(
                                FAVORITES_MIN_HEIGHT,
                                (total - 300.0).max(FAVORITES_MIN_HEIGHT),
                            );
                        let favorites_space = if self.show_favorites {
                            favorites_height + 32.0
                        } else {
                            0.0
                        };
                        let max_tree_height = (total - 180.0 - favorites_space).max(100.0);
                        let mut tree_height = self
                            .state
                            .tree_height
                            .unwrap_or(total * 0.4)
                            .clamp(100.0, max_tree_height);
                        ui.label(
                            egui::RichText::new(tr(self.state.language, "樹狀資料夾")).strong(),
                        );
                        ui.push_id("tree", |ui| {
                            egui::ScrollArea::both()
                                .min_scrolled_height(tree_height)
                                .max_height(tree_height)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    let cur = self.current_location();
                                    let reveal = self.tree_reveal.as_ref().map(|r| r.0.clone());
                                    let reveal_root = reveal
                                        .as_deref()
                                        .and_then(|t| pick_reveal_root(&self.tree_roots, t));
                                    let mut tc = TreeCtx {
                                        current: cur.as_deref(),
                                        language: self.state.language,
                                        expanded_paths: &mut self.state.tree_expanded,
                                        expansion_changed: false,
                                        clicked: None,
                                        collapse_all: false,
                                        reveal_done: false,
                                        favorites: &self.state.favorites,
                                        favorite_toggle: None,
                                    };
                                    for (i, root) in self.tree_roots.iter_mut().enumerate() {
                                        let root_reveal =
                                            reveal.as_deref().filter(|_| reveal_root == Some(i));
                                        tree_ui(ui, root, root_reveal, &mut tc);
                                    }
                                    let TreeCtx {
                                        expansion_changed,
                                        clicked,
                                        collapse_all,
                                        reveal_done,
                                        favorite_toggle,
                                        ..
                                    } = tc;
                                    match favorite_toggle {
                                        Some((p, true)) => {
                                            actions.push(UiAction::AddFavorites(vec![p]))
                                        }
                                        Some((p, false)) => {
                                            actions.push(UiAction::RemoveFavorites(vec![p]))
                                        }
                                        None => {}
                                    }
                                    // 到達目標或超過時間（例如磁碟清單還沒讀到）就停止跟隨
                                    if reveal_done
                                        || self
                                            .tree_reveal
                                            .as_ref()
                                            .is_some_and(|r| r.1.elapsed() > TREE_REVEAL_TIMEOUT)
                                    {
                                        self.tree_reveal = None;
                                    }
                                    if collapse_all {
                                        clear_tree_expansion_state(ui.ctx(), &self.tree_roots);
                                        self.state.tree_expanded.clear();
                                        self.tree_reveal = None;
                                        self.state.save();
                                    } else if expansion_changed {
                                        self.state.save();
                                    }
                                    if let Some(p) = clicked {
                                        self.tree_clicked = Some(p.clone());
                                        actions.push(UiAction::Browse(p));
                                    }
                                });
                        });
                        let (split_rect, split_response) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 8.0),
                            egui::Sense::drag(),
                        );
                        if split_response.hovered() || split_response.dragged() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                        }
                        let split_color = if split_response.hovered() || split_response.dragged() {
                            ui.visuals().widgets.hovered.fg_stroke.color
                        } else {
                            ui.visuals().widgets.noninteractive.fg_stroke.color
                        };
                        ui.painter().line_segment(
                            [split_rect.left_center(), split_rect.right_center()],
                            egui::Stroke::new(1.0_f32, split_color),
                        );
                        if split_response.dragged() {
                            tree_height = (tree_height + split_response.drag_delta().y)
                                .clamp(100.0, max_tree_height);
                            self.state.tree_height = Some(tree_height);
                        }
                        if split_response.drag_stopped() {
                            save_tree_height = true;
                        }
                        // ── 我的最愛：放在樹狀資料夾與檔案清單中間 ──
                        if self.show_favorites {
                            ui.label(
                                egui::RichText::new(tr(self.state.language, "我的最愛")).strong(),
                            );
                            ui.push_id("favorites", |ui| {
                                let output = egui::ScrollArea::both()
                                    .min_scrolled_height(favorites_height)
                                    .max_height(favorites_height)
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        self.favorites_panel_ui(ui, &mut actions);
                                    });
                                self.favorites_rect = Some(output.inner_rect);
                            });

                            let (split_rect, split_response) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 8.0),
                                egui::Sense::drag(),
                            );
                            let active = split_response.hovered() || split_response.dragged();
                            if active {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                            }
                            let split_color = if active {
                                ui.visuals().widgets.hovered.fg_stroke.color
                            } else {
                                ui.visuals().widgets.noninteractive.fg_stroke.color
                            };
                            ui.painter().line_segment(
                                [split_rect.left_center(), split_rect.right_center()],
                                egui::Stroke::new(1.0_f32, split_color),
                            );
                            if split_response.dragged() {
                                let max = (total - tree_height - 220.0).max(FAVORITES_MIN_HEIGHT);
                                self.state.favorites_height = Some(
                                    (favorites_height + split_response.drag_delta().y)
                                        .clamp(FAVORITES_MIN_HEIGHT, max),
                                );
                            }
                            if split_response.drag_stopped() {
                                save_tree_height = true;
                            }
                        }
                        ui.horizontal(|ui| {
                            ui.label(tr(self.state.language, "排序"));
                            ui.selectable_value(
                                &mut self.sort.key,
                                SortKey::Name,
                                tr(self.state.language, "名稱"),
                            );
                            ui.selectable_value(
                                &mut self.sort.key,
                                SortKey::Type,
                                tr(self.state.language, "類型"),
                            );
                            ui.selectable_value(
                                &mut self.sort.key,
                                SortKey::Modified,
                                tr(self.state.language, "日期"),
                            );
                            ui.selectable_value(
                                &mut self.sort.key,
                                SortKey::Size,
                                tr(self.state.language, "依檔案大小"),
                            );
                            let label = if self.sort.asc {
                                tr(self.state.language, "遞增 ▲")
                            } else {
                                tr(self.state.language, "遞減 ▼")
                            };
                            if ui.button(label).clicked() {
                                self.sort.asc = !self.sort.asc;
                            }
                        });
                        ui.separator();
                        if self.show_filter {
                            // 檔案清單與濾鏡面板之間也有一條可以拖曳的分隔線
                            let remaining = ui.available_height();
                            let max_filter_height = (remaining - FILE_LIST_MIN_HEIGHT).max(120.0);
                            let mut filter_height = self
                                .state
                                .filter_panel_height
                                .unwrap_or(FILTER_PANEL_DEFAULT_HEIGHT)
                                .clamp(120.0, max_filter_height);
                            let list_height = (remaining - filter_height - 8.0).max(40.0);
                            ui.push_id("files", |ui| {
                                ui.allocate_ui(
                                    egui::vec2(ui.available_width(), list_height),
                                    |ui| {
                                        ui.set_min_height(list_height);
                                        self.file_list_ui(ui, &mut actions);
                                    },
                                );
                            });
                            let (split_rect, split_response) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 8.0),
                                egui::Sense::drag(),
                            );
                            let active = split_response.hovered() || split_response.dragged();
                            if active {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                            }
                            let split_color = if active {
                                ui.visuals().widgets.hovered.fg_stroke.color
                            } else {
                                ui.visuals().widgets.noninteractive.fg_stroke.color
                            };
                            ui.painter().line_segment(
                                [split_rect.left_center(), split_rect.right_center()],
                                egui::Stroke::new(1.0_f32, split_color),
                            );
                            if split_response.dragged() {
                                // 往下拖：檔案清單變高、濾鏡面板變矮
                                filter_height = (filter_height - split_response.drag_delta().y)
                                    .clamp(120.0, max_filter_height);
                                self.state.filter_panel_height = Some(filter_height);
                            }
                            if split_response.drag_stopped() {
                                save_tree_height = true;
                            }
                            ui.push_id("filter", |ui| {
                                self.filter_panel_ui(ui);
                            });
                        } else {
                            ui.push_id("files", |ui| {
                                self.file_list_ui(ui, &mut actions);
                            });
                        }
                    });
                if save_tree_height {
                    self.state.save();
                }
            }
        }

        // ── 中央顯示區 ──
        let fit = self.fit;
        let reset_scroll = self.page != self.last_scroll_page;
        self.last_scroll_page = self.page;
        let has_book = self.book.is_some();
        let mut nav: Option<Nav> = None;

        let mut video_panicked = false; // [video-safety]
                                        // 中央區域底色：淺色沿用原本的 12／24，深色（近黑色）用 0／10
        let center_gray = match (ctx.theme() == egui::Theme::Dark, browsing) {
            (true, true) => 0,
            (true, false) => 10,
            (false, true) => 12,
            (false, false) => 24,
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(egui::Color32::from_gray(center_gray)))
            .show(ctx, |ui| {
                if browsing {
                    self.thumbs_ui(ui, &mut actions);
                    return;
                }

                if self.document.is_some() {
                    if ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
                        let steps = ctrl_wheel_steps(ctx, &mut self.zoom_wheel_accum);
                        if steps != 0 {
                            let zoom = self.document_zoom() as i32 + steps * 10;
                            self.set_document_zoom(zoom.max(0) as u32);
                        }
                    }
                    let zoom = self.document_zoom();
                    if let Some(view) = self.document.as_mut() {
                        match view.show(ui, zoom) {
                            Some(document_view::LinkAction::External(url)) => {
                                ctx.open_url(egui::OpenUrl::new_tab(url));
                            }
                            Some(document_view::LinkAction::Jump(block)) => {
                                view.jump_to(block);
                                ctx.request_repaint();
                            }
                            None => {}
                        }
                    }
                    return;
                }

                if let Some(player) = self.video_player.as_mut() {
                    let available = ui.available_size();
                    let aspect = if player.size.y > 0.0 {
                        player.size.x / player.size.y
                    } else {
                        16.0 / 9.0
                    };
                    let size = egui::vec2(
                        available.x.min(available.y * aspect),
                        (available.x / aspect).min(available.y),
                    );
                    ui.vertical_centered(|ui| {
                        let response = player.render_frame(ui, size);
                        if response.clicked() {
                            if player.player_state.get() == egui_video::PlayerState::Playing {
                                player.pause();
                            } else {
                                player.resume();
                            }
                        }
                    });
                    // 滑鼠滾輪調整音量：往上滾加大、往下滾減小（每個滾輪刻度約 5%）
                    if ui.ui_contains_pointer() {
                        // Ctrl+滾輪是縮放用的，不要同時改音量
                        let wheel = ui.input(|i| {
                            if i.modifiers.ctrl || i.modifiers.command {
                                0.0
                            } else {
                                i.raw_scroll_delta.y
                            }
                        });
                        if wheel != 0.0 {
                            let volume = (player.options.audio_volume.get() + wheel / 1000.0)
                                .clamp(0.0, 1.0);
                            player.options.set_audio_volume(volume);
                        }
                    }
                    // [video-safety] 解碼器內部 panic 時，標記起來，等這一幀結束後關閉播放器
                    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        player.process_state()
                    }))
                    .is_err()
                    {
                        video_panicked = true;
                        return;
                    }
                    ctx.request_repaint_after(Duration::from_millis(30));
                    return;
                }

                let panel = ui.available_rect_before_wrap();

                if imgs.is_empty() {
                    ui.centered_and_justified(|ui| {
                        if !errors.is_empty() {
                            ui.label(errors.join("\n"));
                        } else if !has_book {
                            ui.label(status_text.clone());
                        } else if pending {
                            ui.label(tr(self.state.language, "載入中…"));
                        }
                    });
                    return;
                }

                let spread_enabled = self.spread;
                let cover_blank =
                    spread_enabled && self.cover_alone && self.page == 0 && imgs.len() == 1;
                let total_w: f32 = imgs.iter().map(|(_, s)| s.x).sum::<f32>()
                    + if cover_blank {
                        imgs.first().map(|(_, size)| size.x).unwrap_or(0.0)
                    } else {
                        0.0
                    };
                let max_h = imgs.iter().map(|(_, s)| s.y).fold(0.0f32, f32::max);
                // Ctrl+滾輪縮放：以目前縮放模式的大小為 100%，縮放時滑鼠下的位置保持不動。
                // 切換符合視窗／寬度／原始大小時回到 100%。
                if self.zoom_fit != fit {
                    self.zoom_fit = fit;
                    self.reader_zoom = 100;
                }
                if ui.rect_contains_pointer(panel) {
                    let steps = ctrl_wheel_steps(ctx, &mut self.zoom_wheel_accum);
                    let old = self.reader_zoom;
                    let new = (old as i64 + steps as i64 * READER_ZOOM_STEP as i64)
                        .clamp(READER_ZOOM_MIN as i64, READER_ZOOM_MAX as i64)
                        as u32;
                    if new != old {
                        self.reader_zoom = new;
                        if let Some(pointer) = ctx.input(|i| i.pointer.latest_pos()) {
                            let under_pointer = pointer - panel.min;
                            let ratio = new as f32 / old as f32;
                            let target =
                                (self.reader_scroll_offset + under_pointer) * ratio - under_pointer;
                            self.reader_scroll_target = Some(target.max(egui::Vec2::ZERO));
                        }
                    }
                }
                let zoom = self.reader_zoom as f32 / 100.0;
                let scale = zoom
                    * match fit {
                        Fit::Window => (panel.width() / total_w).min(panel.height() / max_h),
                        Fit::Width => panel.width() / total_w,
                        Fit::Original => 1.0,
                    };

                if fit == Fit::Window && self.reader_zoom == 100 {
                    // 沒有放大縮小的「符合視窗」不需要捲軸
                    self.reader_scroll_offset = egui::Vec2::ZERO;
                    self.reader_scroll_target = None;
                    let (rect, page_response) =
                        ui.allocate_exact_size(panel.size(), egui::Sense::click());
                    paint_pages(
                        ui.painter(),
                        rect,
                        &imgs,
                        PagePaintOptions {
                            scale,
                            cover_blank,
                            first_page_right: self.rtl,
                            magnifier: self.magnifier_active,
                            magnifier_zoom: self.magnifier_zoom(),
                            magnifier_size: self.magnifier_size(),
                            pointer: ctx.input(|i| i.pointer.latest_pos()),
                        },
                    );
                    // 用這個區域自己的 response 判斷點擊：上面蓋著選單 / 視窗時不會被當成點到頁面
                    if page_response.clicked() {
                        nav = Some(Nav::Right);
                    }
                    if page_response.secondary_clicked() {
                        nav = Some(Nav::Left);
                    }
                    if page_response.middle_clicked() {
                        toggle_magnifier = true;
                    }
                } else {
                    let mut area = egui::ScrollArea::both().auto_shrink([false, false]);
                    if reset_scroll {
                        area = area.scroll_offset(egui::Vec2::ZERO);
                        self.reader_scroll_target = None;
                    } else if let Some(target) = self.reader_scroll_target.take() {
                        area = area.scroll_offset(target);
                    }
                    let previous_style = apply_page_scrollbar_style(ui);
                    let output = area.show(ui, |ui| {
                        let size = egui::vec2(
                            (total_w * scale).max(panel.width()),
                            (max_h * scale).max(panel.height()),
                        );
                        let (rect, page_response) =
                            ui.allocate_exact_size(size, egui::Sense::click());
                        paint_pages(
                            ui.painter(),
                            rect,
                            &imgs,
                            PagePaintOptions {
                                scale,
                                cover_blank,
                                first_page_right: self.rtl,
                                magnifier: self.magnifier_active,
                                magnifier_zoom: self.magnifier_zoom(),
                                magnifier_size: self.magnifier_size(),
                                pointer: ctx.input(|i| i.pointer.latest_pos()),
                            },
                        );
                        if page_response.clicked() {
                            nav = Some(Nav::Right);
                        }
                        if page_response.secondary_clicked() {
                            nav = Some(Nav::Left);
                        }
                        if page_response.middle_clicked() {
                            toggle_magnifier = true;
                        }
                    });
                    self.reader_scroll_offset = output.state.offset;
                    restore_ui_style(ui, previous_style);
                }
            });

        // ── 套用操作結果 ──
        for a in actions {
            match a {
                UiAction::Open(p) => self.open_entry(p),
                UiAction::Delete(paths) => self.request_delete(paths, false),
                UiAction::Cut(paths) => self.clip_paths(ctx, paths, ClipMode::Cut),
                UiAction::Copy(paths) => self.clip_paths(ctx, paths, ClipMode::Copy),
                UiAction::Paste => self.paste_clipboard(),
                UiAction::Browse(d) => self.browse_to(d),
                UiAction::CloseBook => self.close_book(),
                UiAction::GotoPage(i) => {
                    if i < self.book_len() {
                        self.page = i;
                    }
                }
                UiAction::AddFavorites(paths) => self.add_favorites(paths),
                UiAction::RemoveFavorites(paths) => self.remove_favorites(&paths),
            }
            ctx.request_repaint();
        }

        // 刪除確認視窗
        self.delete_dialog_ui(ctx);

        if toggle_magnifier {
            self.magnifier_active = !self.magnifier_active;
        }

        if let Some(p) = open_selected {
            self.open_entry(p);
            ctx.request_repaint();
        }

        match nav {
            Some(Nav::Left) => {
                self.go_prev(ctx);
                ctx.request_repaint();
            }
            Some(Nav::Right) => {
                self.go_next(ctx);
                ctx.request_repaint();
            }
            None => {}
        }
        match jump {
            Some(0) if self.document.is_some() => self.switch_document(false),
            Some(3) if self.document.is_some() => self.switch_document(true),
            Some(0) if self.video_player.is_some() => self.switch_video(false),
            Some(0) if browsing => self.switch_browse_folder(false),
            Some(0) => self.switch_book(false),
            Some(1) => self.go_prev(ctx),
            Some(2) => self.go_next(ctx),
            Some(3) if self.video_player.is_some() => self.switch_video(true),
            Some(3) if browsing => self.switch_browse_folder(true),
            Some(3) => self.switch_book(true),
            _ => {}
        }
        if let Some(p) = new_page {
            self.page = p;
            ctx.request_repaint();
        }

        if let Some(encoding) = new_encoding {
            self.persist_document();
            if let Some(path) = self.document.as_ref().map(|d| d.path.clone()) {
                self.start_open_document(path, encoding);
            }
        }

        if close_requested {
            self.close_book();
            ctx.request_repaint();
        }
        if go_up {
            self.go_up_dir();
            ctx.request_repaint();
        }
        if want_refresh {
            self.refresh();
            ctx.request_repaint();
        }
        if self.sort != sort_before {
            self.apply_sort();
            ctx.request_repaint();
        }

        let preferences_after = (self.spread, self.rtl, self.cover_alone, self.fit, self.sort);
        if preferences_after != preferences_before {
            self.remember_preferences();
            self.save_due = Some(Instant::now() + Duration::from_millis(1000));
        }

        if toggle_fullscreen {
            self.fullscreen = !self.fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
        }

        if want_open_file {
            if let Some(p) = rfd::FileDialog::new()
                .add_filter(
                    tr(self.state.language, "漫畫 / 圖片 / 影片 / 文件"),
                    &[
                        "zip", "cbz", "rar", "cbr", "7z", "cb7", "jpg", "jpeg", "png", "gif",
                        "bmp", "webp", "tif", "tiff", "psd", "psb", "avif", "jxl", "clip", "svg",
                        "svgz", "pdf", "webm", "flv", "mpg", "mpeg", "mkv", "avi", "wmv", "rmvb",
                        "mp4", "mov", "txt", "text", "log", "md", "markdown", "doc", "docx",
                        "docm", "odt",
                    ],
                )
                .pick_file()
            {
                self.open_path(p);
            }
            ctx.request_repaint();
        }
        if want_open_dir {
            if let Some(p) = rfd::FileDialog::new().pick_folder() {
                self.browse_to(p);
            }
            ctx.request_repaint();
        }

        if matches!(self.playback, Playback::Forward | Playback::Reverse) {
            if self.book.is_none() && self.loading.is_none() {
                self.stop_playback();
            } else if self.book.is_some() && self.loading.is_none() {
                let pages = self.visible_pages(ctx);
                let key = PlaybackKey {
                    book: self.book_path.clone(),
                    pages: pages.clone(),
                    reverse: self.playback == Playback::Reverse,
                    spread: self.spread,
                };
                if self.playback_key.as_ref() != Some(&key) {
                    self.playback_key = Some(key);
                    self.playback_due = None;
                    self.anim_page = self.page;
                    self.anim_start = Instant::now();
                    self.anim_started = false;
                }

                let ready = pages
                    .iter()
                    .all(|i| !matches!(self.cache.get(i), None | Some(Slot::Pending)));
                if ready {
                    let now = Instant::now();
                    if self.playback_due.is_some_and(|due| now >= due) {
                        if self.playback == Playback::Forward {
                            self.go_next(ctx);
                        } else {
                            self.go_prev(ctx);
                        }
                        self.playback_due = None;
                        self.playback_key = None;
                        self.anim_page = self.page;
                        self.anim_start = now;
                        self.anim_started = false;
                        ctx.request_repaint();
                    } else if self.playback_due.is_none() {
                        let animation_duration = pages
                            .iter()
                            .filter_map(|i| match self.cache.get(i) {
                                Some(Slot::Ready(image)) => image.animation_duration(),
                                _ => None,
                            })
                            .max();
                        let spread_interval = if self.spread {
                            self.playback_interval.saturating_mul(2)
                        } else {
                            self.playback_interval
                        };
                        let delay = animation_duration.unwrap_or(spread_interval);
                        self.playback_due = Some(now + delay);
                    }
                    if let Some(due) = self.playback_due {
                        ctx.request_repaint_after(due.saturating_duration_since(Instant::now()));
                    }
                }
            }
        }

        if video_panicked {
            // [video-safety] 影片解碼器內部發生錯誤（常見於格式特殊的 AVI / MPG）：關掉播放器並提示
            self.close_book();
            self.notice = Some((
                "這部影片無法播放（解碼器發生內部錯誤）".to_string(),
                Instant::now(),
            ));
        }
        // 影片音量有變動（滑桿或 ↑ / ↓）：記下來，稍後寫入設定檔（拖動滑桿時不會每幀寫硬碟）
        if let Some(player) = self.video_player.as_ref() {
            let volume = player.options.audio_volume.get();
            if volume.is_finite() {
                let volume = volume.clamp(0.0, 1.0);
                if (volume - self.video_volume).abs() > 0.001 {
                    self.video_volume = volume;
                    self.state.video_volume = Some(volume);
                    self.save_due = Some(Instant::now() + Duration::from_millis(1000));
                }
            }
        }
        if self.book.is_some() && self.page != self.saved_page {
            self.persist();
        }
        self.persist_document();
        if let Some(due) = self.save_due {
            let closing = ctx.input(|i| i.viewport().close_requested());
            let now = Instant::now();
            if closing || now >= due {
                self.state.save();
                self.save_due = None;
            } else {
                ctx.request_repaint_after(due - now);
            }
        }
    }
}

// ───────────────────────── 字型與進入點 ─────────────────────────

/// egui 內建字型沒有中日文，所以載入系統上的 CJK 字型
fn setup_fonts(ctx: &egui::Context) {
    let candidates = [
        r"C:\Windows\Fonts\msjh.ttc", // 微軟正黑體
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\meiryo.ttc",
        r"C:\Windows\Fonts\YuGothM.ttc",
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert("cjk".to_owned(), document_view::leak_font(bytes));
            #[cfg(target_os = "macos")]
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "cjk".to_owned());
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .push("cjk".to_owned());
            }
            document_view::install_base_fonts(ctx, fonts);
            return;
        }
    }
    document_view::install_base_fonts(ctx, egui::FontDefinitions::default());
}

/// 視窗左上角與工作列的圖示（從 assets/icon.ico 載入）
fn load_window_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(include_bytes!("../assets/icon.ico"))
        .ok()?
        .to_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

fn main() -> eframe::Result<()> {
    let arg = std::env::args_os().nth(1).map(PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: {
            let mut vb = egui::ViewportBuilder::default()
                .with_inner_size([1280.0, 800.0])
                .with_min_inner_size([640.0, 400.0])
                .with_title("RY MangaReader");
            if let Some(icon) = load_window_icon() {
                vb = vb.with_icon(icon);
            }
            vb
        },
        ..Default::default()
    };
    eframe::run_native(
        "RY MangaReader",
        options,
        Box::new(move |cc| {
            setup_fonts(&cc.egui_ctx);
            install_theme_visuals(&cc.egui_ctx);
            Ok(Box::new(App::new(arg, cc.egui_ctx.clone())))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 內文與程式碼兩種字族都要補齊字型，否則會顯示成方框
    #[cfg(windows)]
    #[test]
    fn document_fonts_cover_every_family() {
        const TEXT: &str = "◦▪─│┌○□★简体한국어ไทย→①";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, TEXT).unwrap();
        let ctx = egui::Context::default();
        setup_fonts(&ctx);
        document_view::prepare_fonts(&document::load(&path, None, 0).unwrap());
        document_view::apply_pending_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        for font in [
            egui::FontId::proportional(16.0),
            egui::FontId::monospace(16.0),
        ] {
            let lacking: String = TEXT
                .chars()
                .filter(|c| !ctx.fonts(|f| f.has_glyph(&font, *c)))
                .collect();
            assert_eq!(lacking, "", "{font:?}");
        }
    }

    fn entry(name: &str, kind: EntryKind, size: u64, modified_secs: u64) -> FileEntry {
        let ext = Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        FileEntry {
            path: PathBuf::from(name),
            name: name.to_string(),
            name_lower: name.to_lowercase(),
            ext: if kind == EntryKind::Folder {
                String::new()
            } else {
                ext
            },
            modified: UNIX_EPOCH + Duration::from_secs(modified_secs),
            size,
            kind,
        }
    }

    fn names(entries: &[FileEntry]) -> Vec<&str> {
        entries.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn natural_cmp_orders_numbers_by_value() {
        assert_eq!(natural_cmp("page2", "page10"), Ordering::Less);
        assert_eq!(natural_cmp("page10", "page2"), Ordering::Greater);
        assert_eq!(natural_cmp("Page2", "page2"), Ordering::Equal);
        assert_eq!(natural_cmp("a01", "a1"), Ordering::Equal);
        assert_eq!(natural_cmp("a", "a1"), Ordering::Less);
        assert_eq!(natural_cmp("第2話", "第10話"), Ordering::Less);
        // 超過 u64 的數字也不會溢位
        assert_eq!(
            natural_cmp("x99999999999999999999999", "x100000000000000000000000"),
            Ordering::Less
        );
        let mut list = vec!["img10.jpg", "img9.jpg", "IMG1.jpg", "img100.jpg"];
        list.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(list, ["IMG1.jpg", "img9.jpg", "img10.jpg", "img100.jpg"]);
    }

    #[test]
    fn legacy_zip_names_detect_encoding() {
        // 這個測試會讀全域的介面語言偏好，固定成預設值（Big5 優先）
        NAME_ENCODING_HINT.store(0, AtomicOrdering::Relaxed);
        let encode = |enc: &'static encoding_rs::Encoding, names: &[&str]| -> Vec<Vec<u8>> {
            names.iter().map(|n| enc.encode(n).0.into_owned()).collect()
        };
        let cases: [(&'static encoding_rs::Encoding, &[&str], LegacyEnc); 3] = [
            (
                encoding_rs::BIG5,
                &["漫畫第01卷/封面.jpg", "漫畫第01卷/第001頁.jpg"],
                LegacyEnc::Big5,
            ),
            (
                encoding_rs::GBK,
                &["漫画第01卷/封面.jpg", "漫画第01卷/第001页.jpg"],
                LegacyEnc::Gbk,
            ),
            (
                encoding_rs::SHIFT_JIS,
                &["まんが/かばー.jpg", "まんが/ページ001.jpg"],
                LegacyEnc::ShiftJis,
            ),
        ];
        for (enc, list, expected) in cases {
            let raws = encode(enc, list);
            let refs: Vec<&[u8]> = raws.iter().map(|r| r.as_slice()).collect();
            let detected = detect_legacy_name_encoding(&refs);
            assert!(detected == expected, "{} 判斷錯誤", enc.name());
            assert_eq!(decode_name_with(&raws[0], detected), list[0]);
        }
        // UTF-8 檔名不受舊式編碼影響
        assert_eq!(
            decode_name_with("中文.jpg".as_bytes(), LegacyEnc::ShiftJis),
            "中文.jpg"
        );
    }

    #[test]
    fn sort_entries_keeps_folders_first() {
        let mut v = vec![
            entry("b10.jpg", EntryKind::Image, 30, 3),
            entry("zeta", EntryKind::Folder, 9999, 1),
            entry("b2.png", EntryKind::Image, 10, 2),
            entry("alpha", EntryKind::Folder, 1, 5),
            entry("a.zip", EntryKind::Archive, 20, 1),
        ];
        sort_entries(
            &mut v,
            SortSpec {
                key: SortKey::Name,
                asc: true,
            },
        );
        assert_eq!(names(&v), ["alpha", "zeta", "a.zip", "b2.png", "b10.jpg"]);
        sort_entries(
            &mut v,
            SortSpec {
                key: SortKey::Name,
                asc: false,
            },
        );
        assert_eq!(names(&v), ["zeta", "alpha", "b10.jpg", "b2.png", "a.zip"]);
        // 大小排序：資料夾的 metadata 長度沒有意義，資料夾仍依名稱
        sort_entries(
            &mut v,
            SortSpec {
                key: SortKey::Size,
                asc: true,
            },
        );
        assert_eq!(names(&v), ["alpha", "zeta", "b2.png", "a.zip", "b10.jpg"]);
        sort_entries(
            &mut v,
            SortSpec {
                key: SortKey::Type,
                asc: true,
            },
        );
        assert_eq!(names(&v), ["alpha", "zeta", "b10.jpg", "b2.png", "a.zip"]);
        sort_entries(
            &mut v,
            SortSpec {
                key: SortKey::Modified,
                asc: true,
            },
        );
        assert_eq!(names(&v), ["zeta", "alpha", "a.zip", "b2.png", "b10.jpg"]);
    }

    #[test]
    fn rubber_band_covers_touched_cells_only() {
        // 3 欄、每格 100×80，共 7 個項目（最後一列只有 1 個）
        let band = |x0: f32, y0: f32, x1: f32, y1: f32| {
            thumbs_in_band(
                egui::Rect::from_two_pos(egui::pos2(x0, y0), egui::pos2(x1, y1)),
                100.0,
                80.0,
                3,
                7,
            )
            .into_iter()
            .collect::<Vec<_>>()
        };
        assert_eq!(band(50.0, 40.0, 150.0, 100.0), [0, 1, 3, 4]);
        // 往左上拖也一樣
        assert_eq!(band(150.0, 100.0, 50.0, 40.0), [0, 1, 3, 4]);
        // 拖到最後一列右邊的空白：不存在的項目不算
        assert_eq!(band(150.0, 170.0, 290.0, 230.0), Vec::<usize>::new());
        assert_eq!(band(0.0, 170.0, 290.0, 230.0), [6]);
        // 拖過右側欄位以外的空白：只算到最後一欄
        assert_eq!(band(250.0, 10.0, 900.0, 20.0), [2]);
    }

    #[test]
    fn item_count_messages_are_localized() {
        let message = format!("已移到資源回收桶：{}", items_count_message(3));
        assert_eq!(
            localize_message(Language::English, &message),
            "Moved to the Recycle Bin: 3 items"
        );
        assert_eq!(
            localize_message(Language::Japanese, &items_count_message(2)),
            "2 個の項目"
        );
        assert_eq!(item_count_text(Language::English, 1), "1 item");
        let one = [PathBuf::from("a").join("圖.png")];
        assert_eq!(items_name(&one), "圖.png");
        assert_eq!(
            clipboard_text(&[PathBuf::from("x"), PathBuf::from("y")]),
            "x\ny"
        );
    }

    #[test]
    fn state_round_trips_and_keeps_recent_order() {
        let mut st = State {
            last_dir: Some(r"D:\漫畫\作品".to_string()),
            spread: Some(true),
            rtl: Some(false),
            cover_alone: Some(true),
            fit: Some(Fit::Width),
            sort_key: Some(SortKey::Size),
            sort_asc: Some(false),
            show_sidebar: Some(true),
            tree_height: Some(240.5),
            language: Language::Japanese,
            theme: ThemeChoice::Dark,
            video_volume: Some(0.35),
            show_filter: Some(true),
            filter_panel_height: Some(310.0),
            ui_zoom: Some(1.3),
            filter: FilterSettings {
                enabled: true,
                scale: 75,
                width: 1280,
                height: 720,
                basis: FilterBasis::WidthHeight,
                algo: FilterAlgo::Halftone,
                tone_enabled: true,
                brightness: -15,
                contrast: 30,
                gamma: 140,
                auto_levels: true,
            },
            document_zoom: Some(130),
            magnifier_zoom: Some(4.0),
            magnifier_size: Some(320.0),
            tree_follow: Some(false),
            favorites: vec![
                PathBuf::from(r"D:\漫畫\合集.zip"),
                PathBuf::from(r"E:\影片"),
            ],
            show_favorites: Some(true),
            favorites_height: Some(180.0),
            ..State::default()
        };

        st.tree_expanded.insert(r"D:\漫畫".to_string());
        st.touch_pos(r"D:\a.zip".to_string(), 3);
        st.touch_pos(r"D:\b.zip".to_string(), 7);
        st.touch_pos(r"D:\a.zip".to_string(), 4); // 再讀一次，變成最近使用

        let parsed = State::parse(&st.serialize());
        assert_eq!(parsed.last_dir, st.last_dir);
        assert_eq!(parsed.spread, Some(true));
        assert_eq!(parsed.rtl, Some(false));
        assert_eq!(parsed.cover_alone, Some(true));
        assert!(parsed.fit == Some(Fit::Width));
        assert!(parsed.sort_key == Some(SortKey::Size));
        assert_eq!(parsed.sort_asc, Some(false));
        assert_eq!(parsed.show_sidebar, Some(true));
        assert_eq!(parsed.tree_height, Some(240.5));
        assert!(parsed.language == Language::Japanese);
        assert!(parsed.theme == ThemeChoice::Dark);
        assert_eq!(parsed.video_volume, Some(0.35));
        assert_eq!(parsed.show_filter, Some(true));
        assert_eq!(parsed.filter_panel_height, Some(310.0));
        assert_eq!(parsed.ui_zoom, Some(1.3));
        assert_eq!(parsed.filter, st.filter);
        assert_eq!(parsed.magnifier_zoom, Some(4.0));
        assert_eq!(parsed.document_zoom, Some(130));
        assert_eq!(parsed.magnifier_size, Some(320.0));
        assert_eq!(parsed.tree_follow, Some(false));
        assert_eq!(parsed.favorites, st.favorites);
        assert_eq!(parsed.show_favorites, Some(true));
        assert_eq!(parsed.favorites_height, Some(180.0));
        assert!(parsed.tree_expanded.contains(r"D:\漫畫"));
        assert_eq!(parsed.pos.get(r"D:\a.zip").map(|p| p.0), Some(4));
        assert_eq!(parsed.pos.get(r"D:\b.zip").map(|p| p.0), Some(7));
        let seq = |k: &str| parsed.pos.get(k).map(|p| p.1).unwrap_or(0);
        assert!(
            seq(r"D:\a.zip") > seq(r"D:\b.zip"),
            "最近使用的順序沒有保留"
        );
    }

    #[test]
    fn state_parse_ignores_garbage() {
        let st = State::parse("fit\tbogus\nvideo_volume\tNaN\ntree_height\tinf\n不是數字\tx\n\n");
        assert!(st.fit.is_none());
        assert!(st.video_volume.is_none());
        assert!(st.tree_height.is_none());
        assert!(st.pos.is_empty());
        let st = State::parse("video_volume\t9\n");
        assert_eq!(st.video_volume, Some(1.0));
    }

    #[test]
    fn trim_pos_drops_least_recently_used() {
        let mut st = State::default();
        for i in 0..POS_LIMIT + 5 {
            st.touch_pos(format!("book{i}"), i);
        }
        st.touch_pos("book0".to_string(), 0); // 最舊的又被讀了一次
        st.trim_pos();
        assert_eq!(st.pos.len(), POS_LIMIT);
        assert!(st.pos.contains_key("book0"));
        assert!(!st.pos.contains_key("book1"));
        assert!(st.pos.contains_key(&format!("book{}", POS_LIMIT + 4)));
    }

    fn test_cache(dir: &Path) -> ThumbnailDiskCache {
        ThumbnailDiskCache {
            directory: dir.join("cache"),
            lock: Arc::new(Mutex::new(())),
            generation: Arc::new(AtomicU64::new(0)),
            tracked_bytes: Arc::new(AtomicU64::new(u64::MAX)),
        }
    }

    #[test]
    fn thumbnail_cache_round_trips_translucent_pixels() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("src.png");
        std::fs::write(&source, b"placeholder").unwrap();
        let cache = test_cache(dir.path());
        let rgba: Vec<u8> = vec![
            255, 0, 0, 255, // 不透明
            0, 255, 0, 128, // 半透明
            10, 20, 30, 0, // 全透明
            200, 100, 50, 64,
        ];
        let image = egui::ColorImage::from_rgba_unmultiplied([2, 2], &rgba);
        cache.save(&source, &image, 0);
        let loaded = cache.load(&source).expect("快取應該讀得回來");
        assert_eq!(loaded.size, image.size);
        // 第二次讀取不能再變暗（B-14：重複預乘）
        assert!(loaded.pixels == image.pixels);
        let again = cache.load(&source).unwrap();
        assert!(again.pixels == image.pixels);

        // 世代不符（使用者剛清過快取）時不寫入
        let other = dir.path().join("other.png");
        std::fs::write(&other, b"x").unwrap();
        cache.save(&other, &image, 99);
        assert!(cache.load(&other).is_none());
    }

    #[test]
    fn thumbnail_cache_rejects_corrupt_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.bin");
        std::fs::write(&path, b"RYTHMB02\x02\0\0\0\x02\0\0\0short").unwrap();
        assert!(read_thumbnail_cache(&path).is_none());
        std::fs::write(&path, b"RYTHMB01\x01\0\0\0\x01\0\0\0\0\0\0\0").unwrap();
        assert!(read_thumbnail_cache(&path).is_none(), "舊版格式要重建");
        let mut huge = b"RYTHMB02".to_vec();
        huge.extend_from_slice(&u32::MAX.to_le_bytes());
        huge.extend_from_slice(&u32::MAX.to_le_bytes());
        std::fs::write(&path, &huge).unwrap();
        assert!(read_thumbnail_cache(&path).is_none());
    }

    #[test]
    fn thumbnail_cache_evicts_least_recently_used() {
        let dir = tempfile::tempdir().unwrap();
        let base = SystemTime::now() - Duration::from_secs(10 * 3600);
        let mut paths = Vec::new();
        for (i, name) in ["a.bin", "b.bin", "c.bin"].iter().enumerate() {
            let path = dir.path().join(name);
            std::fs::write(&path, [0_u8; 100]).unwrap();
            let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            file.set_modified(base + Duration::from_secs(i as u64 * 3600))
                .unwrap();
            paths.push(path);
        }
        // a 最舊，但剛被讀過：應該改成淘汰 b
        touch_thumbnail_cache(&paths[0], SystemTime::now());
        let target = dir.path().join("new.bin");
        let mut total = 0;
        assert!(make_room_with_limit(
            dir.path(),
            &target,
            100,
            300,
            &mut total
        ));
        assert!(paths[0].exists(), "剛用過的不該被刪");
        assert!(!paths[1].exists(), "最久沒用的應該先刪");
        assert!(paths[2].exists());
        assert_eq!(total, 200);
    }

    #[test]
    fn long_strips_keep_resolution_and_are_tiled() {
        let side = MAX_TEXTURE_SIDE;
        // 一般大小不變
        assert_eq!(decoded_target_size(1200, 1800), (1200, 1800));
        // 一般大圖照舊縮到單張貼圖
        assert_eq!(decoded_target_size(8000, 8000), (side, side));
        let (w, h) = decoded_target_size(6000, 4000);
        assert!(w <= side && h <= side);
        // 條漫：保留原解析度
        assert_eq!(decoded_target_size(800, 20000), (800, 20000));
        // 很寬很長的條漫：短邊與總像素都受限
        let (w, h) = decoded_target_size(5000, 15000);
        assert!(w <= side);
        assert!((w as u64) * (h as u64) <= MAX_TILED_PIXELS);
        assert!(h > side, "長邊仍應保留超過單張貼圖的解析度");

        // 切塊後拼回來要和原圖一模一樣
        let (w, h) = (3usize, side as usize * 2 + 5);
        let pixels: Vec<egui::Color32> = (0..w * h)
            .map(|i| egui::Color32::from_rgb((i % 251) as u8, (i / 251 % 251) as u8, 7))
            .collect();
        let tiled = tile_image(egui::ColorImage {
            size: [w, h],
            pixels: pixels.clone(),
        });
        assert_eq!(tiled.size, [w, h]);
        assert_eq!(tiled.tiles.len(), 3);
        let mut rebuilt = vec![egui::Color32::TRANSPARENT; w * h];
        for (tile, rect) in &tiled.tiles {
            assert!(tile.size[0] <= side as usize && tile.size[1] <= side as usize);
            let (x0, y0) = (rect.min.x as usize, rect.min.y as usize);
            for y in 0..tile.size[1] {
                for x in 0..tile.size[0] {
                    rebuilt[(y0 + y) * w + x0 + x] = tile.pixels[y * tile.size[0] + x];
                }
            }
        }
        assert!(rebuilt == pixels);

        // 小圖只有一塊
        let small = tile_image(egui::ColorImage::new([10, 10], egui::Color32::WHITE));
        assert_eq!(small.tiles.len(), 1);
    }

    #[test]
    fn decode_long_strip_keeps_full_width() {
        let img = image::RgbaImage::from_pixel(300, 9000, image::Rgba([1, 2, 3, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let frames = load_page_frames_from_bytes(&png);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].0.size, [300, 9000]);
        assert_eq!(frames[0].0.tiles.len(), 3);
    }

    fn load_page_frames_from_bytes(bytes: &[u8]) -> Vec<(TiledImage, Duration)> {
        safe_decode_page(bytes)
            .unwrap()
            .into_iter()
            .map(|(image, delay)| (tile_image(image), delay))
            .collect()
    }

    #[test]
    fn gif_short_delays_become_100ms() {
        use image::codecs::gif::GifEncoder;
        use image::{Delay, Frame};
        let mut gif = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut gif);
            for (i, ms) in [0_u32, 10, 50].into_iter().enumerate() {
                let buffer =
                    image::RgbaImage::from_pixel(4, 4, image::Rgba([i as u8 * 80, 0, 0, 255]));
                let frame = Frame::from_parts(buffer, 0, 0, Delay::from_numer_denom_ms(ms, 1));
                encoder.encode_frame(frame).unwrap();
            }
        }
        let frames = decode_gif_frames(&gif).expect("多畫格 GIF");
        let delays: Vec<u128> = frames.iter().map(|(_, d)| d.as_millis()).collect();
        assert_eq!(delays, [100, 100, 50]);
    }

    /// 固定種子的簡易亂數（測試可重現，不需要額外套件）
    struct XorShift(u64);
    impl XorShift {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
    }

    /// 對一份有效的檔案做隨機破壞：翻轉位元組、截斷、插入垃圾、改寫檔頭附近的長度欄位
    fn mutate(rng: &mut XorShift, valid: &[u8]) -> Vec<u8> {
        let mut data = valid.to_vec();
        match rng.below(4) {
            0 => {
                for _ in 0..1 + rng.below(8) {
                    let i = rng.below(data.len());
                    data[i] ^= 1 << rng.below(8);
                }
            }
            1 => data.truncate(rng.below(data.len())),
            2 => {
                let at = rng.below(data.len());
                let junk: Vec<u8> = (0..1 + rng.below(64)).map(|_| rng.next() as u8).collect();
                data.splice(at..at, junk);
            }
            _ => {
                // 檔頭附近通常是尺寸與長度欄位，改成極端值最容易觸發配置過大或越界
                let i = rng.below(data.len().min(64));
                data[i] = [0x00, 0xFF, 0x7F, 0x80][rng.below(4)];
            }
        }
        data
    }

    fn encode_sample(format: image::ImageFormat) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(24, 17, |x, y| {
            image::Rgba([(x * 10) as u8, (y * 14) as u8, 90, 200])
        });
        let dynamic = if format == image::ImageFormat::Jpeg {
            image::DynamicImage::ImageRgb8(image::DynamicImage::ImageRgba8(img).to_rgb8())
        } else {
            image::DynamicImage::ImageRgba8(img)
        };
        let mut out = Vec::new();
        dynamic
            .write_to(&mut std::io::Cursor::new(&mut out), format)
            .unwrap();
        out
    }

    /// 簡易 fuzzing：真正的 cargo-fuzz 需要先把程式拆成 library（T-05），
    /// 這裡先用固定種子的大量隨機變形檔，確認圖片解碼不會 panic（panic 會被 catch_unwind 擋下，
    /// 但仍代表解碼器有問題）也不會卡住。
    #[test]
    fn mutated_images_never_panic() {
        let mut samples = vec![
            encode_sample(image::ImageFormat::Png),
            encode_sample(image::ImageFormat::Jpeg),
            encode_sample(image::ImageFormat::Bmp),
            encode_sample(image::ImageFormat::WebP),
        ];
        let mut gif = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
            for i in 0..3_u8 {
                let buffer = image::RgbaImage::from_pixel(8, 8, image::Rgba([i * 70, 20, 30, 255]));
                encoder
                    .encode_frame(image::Frame::from_parts(
                        buffer,
                        0,
                        0,
                        image::Delay::from_numer_denom_ms(40, 1),
                    ))
                    .unwrap();
            }
        }
        samples.push(gif);
        for sample in &samples {
            assert!(decode_page(sample).is_ok(), "原始樣本應該能解碼");
        }
        let mut rng = XorShift(0x5EED_1234_ABCD_0001);
        for round in 0..400 {
            let sample = &samples[round % samples.len()];
            let data = mutate(&mut rng, sample);
            let result = std::panic::catch_unwind(|| decode_page(&data));
            assert!(result.is_ok(), "第 {round} 個變形檔讓解碼器 panic");
        }
    }

    /// ZIP 在畫面執行緒直接開啟（沒有 catch_unwind），變形的 ZIP 絕對不能讓程式 panic
    #[test]
    fn mutated_zips_never_panic() {
        let dir = tempfile::tempdir().unwrap();
        let mut zip_bytes = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut zip_bytes));
            let png = encode_sample(image::ImageFormat::Png);
            for name in ["p10.png", "p2.png", "封面.png"] {
                writer
                    .start_file(name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                writer.write_all(&png).unwrap();
            }
            writer.finish().unwrap();
        }
        let spec = SortSpec {
            key: SortKey::Name,
            asc: true,
        };
        let path = dir.path().join("book.zip");
        std::fs::write(&path, &zip_bytes).unwrap();
        let (mut book, _, _) = Book::open(&path, spec).expect("原始 ZIP 應該能開");
        assert_eq!(book.len(), 3);
        assert_eq!(book.name(0), "p2.png");
        assert!(decode_page(&book.read(0).unwrap()).is_ok());

        let mut rng = XorShift(0x2109_5EED_0000_00F1);
        for round in 0..300 {
            let data = mutate(&mut rng, &zip_bytes);
            std::fs::write(&path, &data).unwrap();
            let result = std::panic::catch_unwind(|| {
                if let Ok((mut book, _, _)) = Book::open(&path, spec) {
                    for i in 0..book.len() {
                        if let Ok(bytes) = book.read(i) {
                            let _ = decode_page(&bytes);
                        }
                    }
                }
            });
            assert!(result.is_ok(), "第 {round} 個變形 ZIP 造成 panic");
        }
    }

    #[test]
    fn corrupt_images_fail_without_panicking() {
        assert!(safe_decode_page(b"").is_err());
        assert!(safe_decode_page(b"GIF89a\x01\x00\x01\x00garbage").is_err());
        assert!(safe_decode_page(b"\x89PNG\r\n\x1a\nnot really").is_err());
        assert!(safe_decode_page(b"RIFF\0\0\0\0WEBPVP8 ").is_err());
    }

    #[test]
    fn every_known_message_is_translated() {
        let has_cjk = |s: &str| s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
        for message in LOCALIZED_MESSAGES {
            let english = localize_message(Language::English, message);
            assert!(!has_cjk(&english), "missing English: {message}");
            let japanese = localize_message(Language::Japanese, message);
            assert_ne!(&japanese, message, "missing Japanese: {message}");
            let simplified = localize_message(Language::SimplifiedChinese, message);
            assert!(
                !simplified.is_empty(),
                "missing Simplified Chinese: {message}"
            );
        }
        // 帶細節的訊息：前綴與細節都要翻譯
        for message in [
            "無法開啟影片：解碼器發生內部錯誤",
            "影片資訊：讀不到影片資訊",
            "無法檢查 PDF 檔案：access denied",
            "無法讀取 PDF：bad header",
        ] {
            let english = localize_message(Language::English, message);
            assert!(
                !has_cjk(&english),
                "missing English: {message} -> {english}"
            );
        }
    }
}
