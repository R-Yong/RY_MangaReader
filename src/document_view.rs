//! 文字文件的顯示：只排版看得到的區塊，並處理捲動位置、連結與字型

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use eframe::egui;
use egui::text::{LayoutJob, TextFormat};
use egui::text_selection::LabelSelectionState;

use crate::document::{text_width_em, Align, Block, BlockKind, Document, Rich};

/// 100% 時的內文字級
const BASE_FONT_SIZE: f32 = 16.0;
/// 內文最寬幾個全形字：行太長不好閱讀
const MAX_LINE_EM: f32 = 54.0;
const LINE_HEIGHT: f32 = 1.55;
const CELL_PADDING: f32 = 6.0;

pub const ZOOM_MIN: u32 = 50;
pub const ZOOM_MAX: u32 = 400;

const BOLD_FAMILY: &str = "ry-bold";

// ───────────────────────── 字型 ─────────────────────────

struct FontStore {
    definitions: egui::FontDefinitions,
    /// 已經檢查過的候選字型（不論有沒有載入都不再檢查）
    tried: HashSet<&'static str>,
    has_bold: bool,
    /// 定義有變動，還沒交給 egui
    dirty: bool,
}

static FONTS: Mutex<Option<FontStore>> = Mutex::new(None);

/// 依序補上的系統字型：主要字型（正黑體）沒有的簡體、韓文、泰文、符號等
const FALLBACK_FONTS: &[&str] = &[
    r"C:\Windows\Fonts\msyh.ttc",
    r"C:\Windows\Fonts\segoeui.ttf",
    r"C:\Windows\Fonts\malgun.ttf",
    r"C:\Windows\Fonts\YuGothM.ttc",
    r"C:\Windows\Fonts\meiryo.ttc",
    r"C:\Windows\Fonts\seguisym.ttf",
    r"C:\Windows\Fonts\seguiemj.ttf",
    r"C:\Windows\Fonts\LeelawUI.ttf",
    r"C:\Windows\Fonts\Nirmala.ttc",
    r"C:\Windows\Fonts\Nirmala.ttf",
    r"C:\Windows\Fonts\ebrima.ttf",
    r"C:\Windows\Fonts\simsun.ttc",
    r"C:\Windows\Fonts\mingliub.ttc",
    r"C:\Windows\Fonts\simsunb.ttf",
    r"C:\Windows\Fonts\cambria.ttc",
    "/System/Library/Fonts/Hiragino Sans GB.ttc",
    "/System/Library/Fonts/AppleSDGothicNeo.ttc",
    "/System/Library/Fonts/Apple Symbols.ttf",
    "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
];

const BOLD_FONTS: &[&str] = &[
    r"C:\Windows\Fonts\msjhbd.ttc",
    r"C:\Windows\Fonts\msyhbd.ttc",
    r"C:\Windows\Fonts\meiryob.ttc",
    r"C:\Windows\Fonts\YuGothB.ttc",
    "/System/Library/Fonts/STHeiti Medium.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc",
];

/// 啟動時呼叫一次：登記基本字型。粗體字族一定要先存在，否則 egui 排版時會 panic。
pub fn install_base_fonts(ctx: &egui::Context, mut definitions: egui::FontDefinitions) {
    let normal = definitions
        .families
        .get(&egui::FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    definitions
        .families
        .insert(egui::FontFamily::Name(BOLD_FAMILY.into()), normal);
    ctx.set_fonts(definitions.clone());
    *lock_fonts() = Some(FontStore {
        definitions,
        tried: HashSet::new(),
        has_bold: false,
        dirty: false,
    });
}

fn lock_fonts() -> std::sync::MutexGuard<'static, Option<FontStore>> {
    FONTS.lock().unwrap_or_else(|e| e.into_inner())
}

/// 字型檔讀進來後要用到程式結束，所以直接保留；複製字型定義時就不必複製整個字型檔
pub fn leak_font(bytes: Vec<u8>) -> egui::FontData {
    egui::FontData::from_static(Box::leak(bytes.into_boxed_slice()))
}

/// 補上文件需要、但目前字型沒有的字。在背景執行緒呼叫（要讀取數十 MB 的字型檔）；
/// 實際套用由 `apply_pending_fonts` 在 UI 執行緒進行。
pub fn prepare_fonts(doc: &Document) {
    let mut guard = lock_fonts();
    let Some(store) = guard.as_mut() else { return };
    if doc.has_bold() && !store.has_bold {
        store.has_bold = true;
        for path in BOLD_FONTS {
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            let id = format!("bold:{path}");
            store
                .definitions
                .font_data
                .insert(id.clone(), leak_font(bytes));
            store
                .definitions
                .families
                .entry(egui::FontFamily::Name(BOLD_FAMILY.into()))
                .or_default()
                .insert(0, id);
            store.dirty = true;
            break;
        }
    }
    // 內文與程式碼的字族不同，要分開檢查：例如等寬字型有「◦」和製表線，但內文字族沒有
    let charset = doc.charset();
    let mut missing = HashSet::new();
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        let mut lacking: Vec<char> = charset.iter().copied().collect();
        for id in store
            .definitions
            .families
            .get(&family)
            .into_iter()
            .flatten()
        {
            if let Some(data) = store.definitions.font_data.get(id) {
                remove_covered(&mut lacking, &data.font, data.index);
            }
        }
        missing.extend(lacking);
    }
    let mut missing: Vec<char> = missing.into_iter().collect();
    for path in FALLBACK_FONTS {
        if missing.is_empty() {
            break;
        }
        if store.tried.contains(path) {
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else {
            store.tried.insert(path);
            continue;
        };
        let before = missing.len();
        remove_covered(&mut missing, &bytes, 0);
        if missing.len() == before {
            continue; // 對這份文件沒有幫助；別的文件可能需要，之後再檢查
        }
        store.tried.insert(path);
        let id = format!("fallback:{path}");
        store
            .definitions
            .font_data
            .insert(id.clone(), leak_font(bytes));
        for family in store.definitions.families.values_mut() {
            family.push(id.clone());
        }
        store.dirty = true;
    }
}

fn remove_covered(missing: &mut Vec<char>, font: &[u8], index: u32) {
    if let Ok(face) = ttf_parser::Face::parse(font, index) {
        missing.retain(|c| face.glyph_index(*c).is_none());
    }
}

/// 有新字型就交給 egui（下一幀生效）
pub fn apply_pending_fonts(ctx: &egui::Context) {
    if let Some(store) = lock_fonts().as_mut() {
        if std::mem::take(&mut store.dirty) {
            ctx.set_fonts(store.definitions.clone());
        }
    }
}

// ───────────────────────── 排版 ─────────────────────────

#[derive(Clone, Copy)]
struct Theme {
    background: egui::Color32,
    text: egui::Color32,
    strong: egui::Color32,
    link: egui::Color32,
    code_background: egui::Color32,
    border: egui::Color32,
}

impl Theme {
    fn new(dark: bool) -> Self {
        let gray = egui::Color32::from_gray;
        if dark {
            Self {
                background: gray(10),
                text: gray(205),
                strong: gray(240),
                link: egui::Color32::from_rgb(110, 170, 255),
                code_background: gray(28),
                border: gray(62),
            }
        } else {
            Self {
                background: gray(252),
                text: gray(35),
                strong: gray(0),
                link: egui::Color32::from_rgb(20, 90, 200),
                code_background: gray(238),
                border: gray(200),
            }
        }
    }
}

struct Layout {
    /// 內文字級
    size: f32,
    /// 內容寬度
    width: f32,
    theme: Theme,
}

/// 一塊文字：位置相對於區塊左上角
struct Piece {
    at: egui::Vec2,
    galley: Arc<egui::Galley>,
    /// 對應的文字（連結點擊時要換算字元位置）；清單符號之類不能點的是 `None`
    source: Option<usize>,
}

enum Decoration {
    None,
    /// 程式碼底色
    Code,
    Rule,
    /// 表格格線：各欄右邊界與是否為標題列、第一列
    Grid {
        edges: Vec<f32>,
        header: bool,
        first: bool,
    },
    Image {
        index: usize,
        rect: egui::Rect,
    },
}

struct Laid {
    /// 區塊總高度，含上方留白
    height: f32,
    top: f32,
    left: f32,
    pieces: Vec<Piece>,
    decoration: Decoration,
}

fn heading_scale(heading: u8) -> f32 {
    match heading {
        1 => 1.9,
        2 => 1.55,
        3 => 1.3,
        4 => 1.15,
        _ => 1.0,
    }
}

impl Layout {
    fn job(&self, rich: &Rich, size: f32, bold: bool, width: f32, align: Align) -> LayoutJob {
        let mut job = LayoutJob::default();
        for (text, style) in rich.runs() {
            let strong = bold || style.bold;
            let family = if style.code {
                egui::FontFamily::Monospace
            } else if strong {
                egui::FontFamily::Name(BOLD_FAMILY.into())
            } else {
                egui::FontFamily::Proportional
            };
            let color = if style.link.is_some() {
                self.theme.link
            } else if strong {
                self.theme.strong
            } else {
                self.theme.text
            };
            let line = |on: bool| {
                if on {
                    egui::Stroke::new(1.0_f32, color)
                } else {
                    egui::Stroke::NONE
                }
            };
            job.append(
                text,
                0.0,
                TextFormat {
                    font_id: egui::FontId::new(if style.code { size * 0.92 } else { size }, family),
                    line_height: Some(size * LINE_HEIGHT),
                    color,
                    background: if style.code {
                        self.theme.code_background
                    } else {
                        egui::Color32::TRANSPARENT
                    },
                    italics: style.italic,
                    underline: line(style.underline || style.link.is_some()),
                    strikethrough: line(style.strike),
                    valign: egui::Align::Center,
                    ..Default::default()
                },
            );
        }
        if job.sections.is_empty() {
            // 空行也要有一行的高度
            job.append(
                "",
                0.0,
                TextFormat {
                    font_id: egui::FontId::proportional(size),
                    line_height: Some(size * LINE_HEIGHT),
                    ..Default::default()
                },
            );
        }
        job.wrap.max_width = width.max(size);
        job.halign = match align {
            Align::Left => egui::Align::LEFT,
            Align::Center => egui::Align::Center,
            Align::Right => egui::Align::RIGHT,
        };
        job
    }

    /// 對齊用：egui 的置中／靠右 galley 以對齊點為原點
    fn anchor(align: Align, width: f32) -> f32 {
        match align {
            Align::Left => 0.0,
            Align::Center => width / 2.0,
            Align::Right => width,
        }
    }

    fn lay_out(&self, doc: &Document, index: usize, fonts: &egui::text::Fonts) -> Laid {
        let block = &doc.blocks[index];
        let size = self.size;
        let mut left = block.quote as f32 * size * 1.2;
        let top = if index == 0 || block.cont || doc.plain {
            0.0
        } else {
            match &block.kind {
                BlockKind::Text { heading, .. } if *heading > 0 => size * 1.0,
                BlockKind::Text { .. } if !block.marker.is_empty() => size * 0.2,
                BlockKind::Text { .. } if doc.format == "DOC" => 0.0,
                BlockKind::Row { first, .. } if !first => 0.0,
                BlockKind::Rule => size * 0.4,
                _ => size * 0.5,
            }
        };
        let mut pieces = Vec::new();
        if block.indent > 0 || !block.marker.is_empty() {
            let gutter = block.indent.max(1) as f32 * size * 1.7;
            if !block.marker.is_empty() {
                let marker = Rich {
                    text: block.marker.clone(),
                    spans: Vec::new(),
                };
                let galley =
                    fonts.layout_job(self.job(&marker, size, false, f32::INFINITY, Align::Left));
                let width = galley.size().x;
                // 編號靠右貼著內文；太長時把內文往右推
                let gap = size * 0.45;
                let x = (gutter - gap - width).max(gutter - size * 1.7).max(0.0);
                left += gutter.max(x + width + gap);
                pieces.push(Piece {
                    at: egui::vec2(block.quote as f32 * size * 1.2 + x, top),
                    galley,
                    source: None,
                });
            } else {
                left += gutter;
            }
        }
        // 縮排再深也要留下可以閱讀的寬度
        left = left.min(self.width * 0.6);
        let width = self.width - left;
        let mut decoration = Decoration::None;
        let content = match &block.kind {
            BlockKind::Text { rich, heading } => {
                let galley = fonts.layout_job(self.job(
                    rich,
                    size * heading_scale(*heading),
                    *heading > 0,
                    width,
                    block.align,
                ));
                let height = galley.size().y;
                pieces.push(Piece {
                    at: egui::vec2(left + Self::anchor(block.align, width), top),
                    galley,
                    source: Some(0),
                });
                height
            }
            BlockKind::Code(text) => {
                let pad = size * 0.6;
                let mut job = LayoutJob::single_section(
                    text.clone(),
                    TextFormat {
                        font_id: egui::FontId::monospace(size * 0.9),
                        line_height: Some(size * 1.4),
                        color: self.theme.text,
                        valign: egui::Align::Center,
                        ..Default::default()
                    },
                );
                job.wrap.max_width = (width - pad * 2.0).max(size);
                let galley = fonts.layout_job(job);
                let height = galley.size().y;
                pieces.push(Piece {
                    at: egui::vec2(left + pad, top + pad),
                    galley,
                    source: None,
                });
                decoration = Decoration::Code;
                height + pad * 2.0
            }
            BlockKind::Row {
                cells,
                widths,
                header,
                first,
            } => {
                let total: f32 = widths.iter().sum::<f32>() * size;
                let scale = size * (width / total.max(1.0)).min(1.0);
                let mut x = left;
                let mut column = 0;
                let mut height = size * LINE_HEIGHT;
                let mut edges = Vec::with_capacity(cells.len());
                for (i, cell) in cells.iter().enumerate() {
                    let end = (column + cell.span).min(widths.len());
                    let cell_width = widths[column.min(end)..end].iter().sum::<f32>() * scale;
                    column = end;
                    let inner = (cell_width - CELL_PADDING * 2.0).max(1.0);
                    let galley = fonts.layout_job(self.job(
                        &cell.rich,
                        size * 0.95,
                        *header,
                        inner,
                        cell.align,
                    ));
                    height = height.max(galley.size().y);
                    pieces.push(Piece {
                        at: egui::vec2(
                            x + CELL_PADDING + Self::anchor(cell.align, inner),
                            top + CELL_PADDING,
                        ),
                        galley,
                        source: Some(i),
                    });
                    x += cell_width;
                    edges.push(x);
                }
                decoration = Decoration::Grid {
                    edges,
                    header: *header,
                    first: *first,
                };
                height + CELL_PADDING * 2.0
            }
            BlockKind::Image(image) => {
                let picture = &doc.images[*image];
                match &picture.pixels {
                    Some(pixels) => {
                        let [w, h] = pixels.size.map(|n| n.max(1) as f32);
                        // 圖片跟著文字大小一起縮放，但不超出內容寬度
                        let zoom = size / BASE_FONT_SIZE;
                        let shown = (picture.width.unwrap_or(w) * zoom).min(width);
                        let rect = egui::Rect::from_min_size(
                            egui::pos2(
                                left + Self::anchor(block.align, width)
                                    - Self::anchor(block.align, shown),
                                top,
                            ),
                            egui::vec2(shown, shown * h / w),
                        );
                        decoration = Decoration::Image {
                            index: *image,
                            rect,
                        };
                        rect.height()
                    }
                    None => {
                        let label = Rich {
                            text: format!("🖼 {}", picture.alt),
                            spans: Vec::new(),
                        };
                        let galley =
                            fonts.layout_job(self.job(&label, size, false, width, Align::Left));
                        let height = galley.size().y;
                        pieces.push(Piece {
                            at: egui::vec2(left, top),
                            galley,
                            source: None,
                        });
                        height
                    }
                }
            }
            BlockKind::Rule => {
                decoration = Decoration::Rule;
                size * 0.8
            }
        };
        Laid {
            height: top + content,
            top,
            left,
            pieces,
            decoration,
        }
    }
}

// ───────────────────────── 檢視 ─────────────────────────

/// 連結被點擊時要做的事
pub enum LinkAction {
    /// 用系統瀏覽器或郵件程式開啟
    External(String),
    /// 捲到文件內的某個區塊
    Jump(usize),
}

pub struct DocumentView {
    pub path: PathBuf,
    pub doc: Document,
    /// 使用者手動指定的編碼（`None` = 自動偵測）
    pub forced_encoding: Option<&'static str>,
    textures: Vec<Option<egui::TextureHandle>>,
    /// 每塊的估計資料：(固定行數, 總字寬 em)
    weights: Vec<(f32, f32)>,
    heights: Vec<f32>,
    measured: Vec<bool>,
    /// 每塊的起點；最後多一個是總高度
    tops: Vec<f32>,
    /// 高度是依哪個 (寬度, 字級) 算的
    layout_key: (f32, f32),
    offset: f32,
    view_height: f32,
    /// 下一幀要捲到的位置：(區塊, 區塊內的比例)
    target: Option<(usize, f32)>,
    /// 捲到最後：後面的區塊高度是估計值，要連續幾幀才會準
    stick_to_end: u8,
    /// 剛換上新字型的頭幾幀，先前量的高度不算數
    settle: u8,
}

impl DocumentView {
    pub fn new(
        path: PathBuf,
        doc: Document,
        forced_encoding: Option<&'static str>,
        position: usize,
    ) -> Self {
        let weights: Vec<(f32, f32)> = doc.blocks.iter().map(estimate).collect();
        let count = doc.blocks.len();
        let mut textures = Vec::new();
        textures.resize_with(doc.images.len(), || None);
        Self {
            path,
            textures,
            weights,
            heights: vec![0.0; count],
            measured: vec![false; count],
            tops: vec![0.0; count + 1],
            layout_key: (0.0, 0.0),
            offset: 0.0,
            view_height: 0.0,
            target: Some(decode_position(position, count)),
            stick_to_end: 0,
            settle: 2,
            doc,
            forced_encoding,
        }
    }

    /// 閱讀進度，存進設定檔用：區塊索引 × 1000 + 區塊內的千分比
    pub fn position(&self) -> usize {
        let (block, fraction) = self.target.unwrap_or_else(|| self.anchor());
        block * 1000 + (fraction * 999.0) as usize
    }

    pub fn progress(&self) -> f32 {
        let range = self.total_height() - self.view_height;
        if range <= 0.5 {
            1.0
        } else {
            (self.offset / range).clamp(0.0, 1.0)
        }
    }

    pub fn seek(&mut self, fraction: f32) {
        let y = (self.total_height() - self.view_height).max(0.0) * fraction;
        self.scroll_to(y);
    }

    pub fn scroll_lines(&mut self, lines: f32) {
        self.scroll_to(self.offset + lines * self.layout_key.1 * LINE_HEIGHT);
    }

    /// 捲動一頁，保留兩行重疊方便接續閱讀
    pub fn scroll_page(&mut self, forward: bool) {
        let step = (self.view_height - self.layout_key.1 * LINE_HEIGHT * 2.0).max(40.0);
        self.scroll_to(self.offset + if forward { step } else { -step });
    }

    pub fn go_to_start(&mut self) {
        self.target = Some((0, 0.0));
    }

    pub fn go_to_end(&mut self) {
        self.stick_to_end = 6;
    }

    pub fn jump_to(&mut self, block: usize) {
        self.target = Some((block.min(self.heights.len().saturating_sub(1)), 0.0));
    }

    fn scroll_to(&mut self, y: f32) {
        let y = y.clamp(0.0, (self.total_height() - self.view_height).max(0.0));
        self.offset = y;
        self.target = Some(self.anchor());
    }

    fn total_height(&self) -> f32 {
        self.tops.last().copied().unwrap_or(0.0)
    }

    fn block_at(&self, y: f32) -> usize {
        self.tops
            .partition_point(|t| *t <= y)
            .saturating_sub(1)
            .min(self.heights.len().saturating_sub(1))
    }

    fn anchor(&self) -> (usize, f32) {
        if self.heights.is_empty() {
            return (0, 0.0);
        }
        let block = self.block_at(self.offset);
        let height = self.heights[block].max(1.0);
        (
            block,
            ((self.offset - self.tops[block]) / height).clamp(0.0, 1.0),
        )
    }

    fn rebuild_tops(&mut self) {
        let mut y = 0.0;
        for (top, height) in self.tops.iter_mut().zip(&self.heights) {
            *top = y;
            y += height;
        }
        if let Some(last) = self.tops.last_mut() {
            *last = y;
        }
    }

    fn measure(&mut self, layout: &Layout, fonts: &egui::text::Fonts, index: usize) -> Laid {
        let laid = layout.lay_out(&self.doc, index, fonts);
        self.heights[index] = laid.height;
        self.measured[index] = true;
        laid
    }

    pub fn show(&mut self, ui: &mut egui::Ui, zoom: u32) -> Option<LinkAction> {
        let theme = Theme::new(ui.visuals().dark_mode);
        let panel = ui.available_rect_before_wrap();
        ui.painter().rect_filled(panel, 0.0, theme.background);
        if self.heights.is_empty() {
            return None;
        }
        let size = BASE_FONT_SIZE * zoom as f32 / 100.0;
        let margin = (size * 1.5).min(panel.width() * 0.06);
        let bar = 16.0;
        let width = (panel.width() - margin * 2.0 - bar)
            .min(size * MAX_LINE_EM)
            .max(size * 4.0)
            .floor();
        let layout = Layout { size, width, theme };
        let view_height = panel.height();

        // 視窗寬度或字級改變：全部重新估計，並停在原本讀到的地方
        if self.layout_key != (width, size) || self.settle > 0 {
            if self.target.is_none() {
                self.target = Some(self.anchor());
            }
            if self.settle > 0 {
                self.settle -= 1;
                ui.ctx().request_repaint();
            }
            self.layout_key = (width, size);
            for (i, (lines, em)) in self.weights.iter().enumerate() {
                self.heights[i] = (lines + em * size / width).max(1.0) * size * LINE_HEIGHT;
            }
            self.measured.fill(false);
            self.rebuild_tops();
        }
        self.view_height = view_height;

        let padding = size * 1.2;
        let mut area = egui::ScrollArea::vertical()
            .id_salt(("document", &self.path))
            .auto_shrink([false, false]);
        if self.stick_to_end > 0 {
            self.stick_to_end -= 1;
            self.target = None;
            self.offset = (self.total_height() - view_height).max(0.0);
            // 先把最後一個畫面的區塊量準，再決定捲動位置
            let ctx = ui.ctx().clone();
            ctx.fonts(|fonts| {
                let mut remaining = view_height;
                for index in (0..self.heights.len()).rev() {
                    if remaining <= 0.0 {
                        break;
                    }
                    if !self.measured[index] {
                        self.measure(&layout, fonts, index);
                    }
                    remaining -= self.heights[index];
                }
            });
            self.rebuild_tops();
            area = area.vertical_scroll_offset(self.total_height() + padding * 2.0);
            ui.ctx().request_repaint();
        } else if let Some((block, fraction)) = self.target.take() {
            if !self.measured[block] {
                let ctx = ui.ctx().clone();
                ctx.fonts(|fonts| {
                    self.measure(&layout, fonts, block);
                });
                self.rebuild_tops();
            }
            // 從頭開始時連同上方留白一起顯示
            let y = self.tops[block] + fraction * self.heights[block];
            area = area.vertical_scroll_offset(if y > 0.0 { y + padding } else { 0.0 });
        }

        let mut action = None;
        let mut correction = 0.0;
        let output = area.show_viewport(ui, |ui, viewport| {
            // 量測看得到的區塊。畫面最上面那塊如果高度和估計不同，
            // 要調整捲動位置讓它的下緣不動，往回捲時畫面才不會跳。
            let scroll = viewport.min.y - padding;
            let mut laid = Vec::new();
            let first = self.block_at(scroll.max(0.0));
            let ctx = ui.ctx().clone();
            ctx.fonts(|fonts| {
                let old = self.heights[first];
                let was_measured = self.measured[first];
                laid.push(self.measure(&layout, fonts, first));
                if !was_measured && scroll > self.tops[first] {
                    correction = self.heights[first] - old;
                }
                let mut y = self.tops[first] + self.heights[first];
                let bottom = viewport.max.y - padding + correction;
                let mut index = first + 1;
                while index < self.heights.len() && y < bottom {
                    laid.push(self.measure(&layout, fonts, index));
                    y += self.heights[index];
                    index += 1;
                }
            });
            self.rebuild_tops();
            ui.set_width(ui.available_width());
            ui.set_height(self.total_height() + padding * 2.0);
            let outer = ui.min_rect();
            let origin = egui::pos2(
                (outer.left() + (outer.width() - width) / 2.0)
                    .max(outer.left())
                    .round(),
                outer.top() + padding - correction,
            );
            for (i, laid) in laid.iter().enumerate() {
                let index = first + i;
                let at = origin + egui::vec2(0.0, self.tops[index]);
                if let Some(clicked) = self.paint(ui, &layout, index, laid, at) {
                    action = Some(clicked);
                }
            }
        });
        let mut state = output.state;
        if correction != 0.0 {
            state.offset.y = (state.offset.y + correction).max(0.0);
            state.store(ui.ctx(), output.id);
            ui.ctx().request_repaint();
        }
        self.offset = (state.offset.y - padding).max(0.0);
        action
    }

    fn paint(
        &mut self,
        ui: &mut egui::Ui,
        layout: &Layout,
        index: usize,
        laid: &Laid,
        at: egui::Pos2,
    ) -> Option<LinkAction> {
        let theme = layout.theme;
        let quote = self.doc.blocks[index].quote;
        let body = egui::Rect::from_min_max(
            at + egui::vec2(laid.left, laid.top),
            at + egui::vec2(layout.width, laid.height),
        );
        let border = egui::Stroke::new(1.0_f32, theme.border);
        for level in 0..quote {
            let x = at.x + level as f32 * layout.size * 1.2 + layout.size * 0.3;
            ui.painter().line_segment(
                [egui::pos2(x, at.y), egui::pos2(x, at.y + laid.height)],
                egui::Stroke::new(3.0_f32, theme.border),
            );
        }
        match &laid.decoration {
            Decoration::None => {}
            Decoration::Code => {
                ui.painter().rect_filled(body, 3.0, theme.code_background);
            }
            Decoration::Rule => {
                let y = body.center().y;
                ui.painter().line_segment(
                    [egui::pos2(body.left(), y), egui::pos2(body.right(), y)],
                    border,
                );
            }
            Decoration::Grid {
                edges,
                header,
                first,
            } => {
                let right = at.x + edges.last().copied().unwrap_or(laid.left);
                let rect = egui::Rect::from_min_max(body.min, egui::pos2(right, body.max.y));
                let painter = ui.painter();
                if *header {
                    painter.rect_filled(rect, 0.0, theme.code_background);
                }
                if *first {
                    painter.line_segment([rect.left_top(), rect.right_top()], border);
                }
                painter.line_segment([rect.left_bottom(), rect.right_bottom()], border);
                painter.line_segment([rect.left_top(), rect.left_bottom()], border);
                for edge in edges {
                    let x = at.x + edge;
                    painter.line_segment(
                        [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                        border,
                    );
                }
            }
            Decoration::Image { index, rect } => {
                if self.textures[*index].is_none() {
                    if let Some(pixels) = &self.doc.images[*index].pixels {
                        self.textures[*index] = Some(ui.ctx().load_texture(
                            format!("document-image-{index}"),
                            pixels.clone(),
                            egui::TextureOptions::LINEAR,
                        ));
                    }
                }
                if let Some(texture) = &self.textures[*index] {
                    let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
                    ui.painter().image(
                        texture.id(),
                        rect.translate(at.to_vec2()),
                        uv,
                        egui::Color32::WHITE,
                    );
                }
            }
        }
        let mut action = None;
        for (n, piece) in laid.pieces.iter().enumerate() {
            let pos = at + piece.at;
            let rect = piece.galley.rect.translate(pos.to_vec2());
            // 用 galley 自己的範圍偵測滑鼠，文字可以拖曳選取並用 Ctrl+C 複製
            let mut sense = egui::Sense::click_and_drag();
            sense.focusable = false;
            let response = ui.interact(rect, ui.id().with(("document-text", index, n)), sense);
            LabelSelectionState::label_text_selection(
                ui,
                &response,
                pos,
                piece.galley.clone(),
                theme.text,
                egui::Stroke::NONE,
            );
            let link = piece
                .source
                .filter(|_| response.hovered())
                .and_then(|source| {
                    let pointer = ui.input(|i| i.pointer.hover_pos())?;
                    self.link_at(index, source, &piece.galley, pointer - pos)
                });
            if let Some(link) = link {
                let target = self.doc.links[link as usize].clone();
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                let clicked = response.clicked();
                response.on_hover_text_at_pointer(crate::display_name(&target));
                if clicked {
                    action = self.resolve_link(&target);
                }
            }
        }
        action
    }

    fn link_at(
        &self,
        index: usize,
        source: usize,
        galley: &egui::Galley,
        at: egui::Vec2,
    ) -> Option<u32> {
        let rich = match &self.doc.blocks[index].kind {
            BlockKind::Text { rich, .. } => rich,
            BlockKind::Row { cells, .. } => &cells.get(source)?.rich,
            _ => return None,
        };
        rich.spans.iter().find(|s| s.style.link.is_some())?;
        // 游標落在行尾空白處不算點到文字
        galley.rows.iter().find(|r| r.rect.contains(at.to_pos2()))?;
        let cursor = galley.cursor_from_pos(at);
        // cursor 是最接近的字元「邊界」；判斷滑鼠在邊界的左邊還是右邊才知道是哪個字
        let boundary = galley.pos_from_cursor(&cursor).min.x;
        let char_index = if at.x < boundary {
            cursor.ccursor.index.checked_sub(1)?
        } else {
            cursor.ccursor.index
        };
        let byte = rich.text.char_indices().nth(char_index)?.0;
        rich.spans.iter().find(|s| byte < s.end)?.style.link
    }

    fn resolve_link(&self, target: &str) -> Option<LinkAction> {
        if let Some(anchor) = target.strip_prefix('#') {
            let decoded = crate::document::percent_decode(anchor);
            // LibreOffice 的標題連結寫成「標題|outline」
            let plain = decoded.split('|').next().unwrap_or(&decoded);
            return [anchor, &decoded, plain, &decoded.to_lowercase()]
                .iter()
                .find_map(|key| self.doc.anchors.get(*key))
                .map(|block| LinkAction::Jump(*block));
        }
        let scheme = target.split(':').next()?.to_ascii_lowercase();
        // 只開網頁與郵件：file:、自訂協定可能被用來執行本機程式
        matches!(scheme.as_str(), "http" | "https" | "mailto")
            .then(|| LinkAction::External(target.to_string()))
    }
}

fn decode_position(position: usize, count: usize) -> (usize, f32) {
    let block = position / 1000;
    if block >= count {
        return (0, 0.0);
    }
    (block, (position % 1000) as f32 / 999.0)
}

/// 還沒排版的區塊大概多高：(固定行數, 會隨寬度折行的總字寬)
fn estimate(block: &Block) -> (f32, f32) {
    match &block.kind {
        BlockKind::Text { rich, heading } => {
            let scale = heading_scale(*heading);
            let lines = rich.text.bytes().filter(|b| *b == b'\n').count() as f32 + 1.0;
            // 每行平均浪費半行寬，所以折行量打折計算
            (lines * scale, text_width_em(&rich.text) * scale * 0.5)
        }
        BlockKind::Code(text) => (
            text.bytes().filter(|b| *b == b'\n').count() as f32 + 1.8,
            text_width_em(text) * 0.3,
        ),
        BlockKind::Row { cells, .. } => {
            let longest = cells
                .iter()
                .map(|c| text_width_em(&c.rich.text))
                .fold(0.0, f32::max);
            (1.5, longest * cells.len() as f32 * 0.7)
        }
        BlockKind::Image(_) => (10.0, 0.0),
        BlockKind::Rule => (0.8, 0.0),
    }
}
