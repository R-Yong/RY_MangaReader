//! 文字文件（TXT、Markdown、DOCX、DOC、ODT）的讀取。
//!
//! 每種格式都轉成同一種「由上到下的區塊清單」（`Document`），畫面只需要認得這一種結構。
//! 清單刻意做成扁平的（表格一列一個區塊），捲動時才能只排版看得到的部分。

mod doc97;
mod docx;
mod encoding;
mod markdown;
mod odt;
mod package;

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use eframe::egui;

pub use encoding::ENCODING_CHOICES;

pub const DOCUMENT_EXTS: &[&str] = &[
    "txt", "text", "log", "md", "markdown", "doc", "docx", "docm", "odt",
];

/// 純文字與 Markdown 檔案的大小上限（解碼後每個字最多約 3 倍，還要加上排版資料）
const MAX_TEXT_BYTES: u64 = 32 << 20;
/// Word / ODT 檔案本身的大小上限（內嵌圖片可能很大，內容另有各自的上限）
const MAX_PACKAGE_BYTES: u64 = 256 << 20;
/// 整份文件最多保留的文字量與區塊數：防止用「重複次數」之類的屬性把小檔案放大
const MAX_TOTAL_TEXT: usize = 96 << 20;
const MAX_BLOCKS: usize = 2_000_000;
/// 單一區塊的文字量；太長的段落切成多塊，才不會為了一行畫面排版整個檔案
const MAX_BLOCK_TEXT: usize = 6_000;
/// 表格單一儲存格最多顯示的文字量（儲存格不能切塊）
const MAX_CELL_TEXT: usize = 60_000;
/// 內嵌圖片：張數、解碼後合計大小、單邊像素
const MAX_IMAGES: usize = 500;
const MAX_IMAGE_TOTAL_BYTES: usize = 256 << 20;
const MAX_IMAGE_SIDE: u32 = 1600;
/// XML 巢狀層數上限（遞迴走訪，避免惡意檔案造成堆疊溢位）
const MAX_DEPTH: usize = 128;

const TOO_LARGE: &str = "文件內容太大，已停止";
const DAMAGED: &str = "文件檔案損毀或不支援";
const ENCRYPTED: &str = "文件有密碼保護，無法開啟";
const OLD_WORD: &str = "不支援 Word 95 以前的 .doc 檔案，請另存為 .docx";
const RTF: &str = "不支援 RTF 格式，請另存為 .docx";

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub code: bool,
    /// `Document::links` 的索引
    pub link: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    /// 這一段的結尾（位元組位置）；開頭就是上一段的結尾
    pub end: usize,
    pub style: Style,
}

/// 一段帶樣式的文字。純文字的 `spans` 是空的，省記憶體。
#[derive(Clone, Default, Debug)]
pub struct Rich {
    pub text: String,
    pub spans: Vec<Span>,
}

impl Rich {
    fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            spans: Vec::new(),
        }
    }

    fn push(&mut self, text: &str, style: Style) {
        if text.is_empty() {
            return;
        }
        let start = self.text.len();
        push_clean(&mut self.text, text);
        let end = self.text.len();
        if end == start {
            return;
        }
        match self.spans.last_mut() {
            Some(last) if last.style == style => last.end = end,
            _ => {
                // 前面有沒記錄樣式的文字時補一段預設樣式
                if self.spans.is_empty() && start > 0 {
                    self.spans.push(Span {
                        end: start,
                        style: Style::default(),
                    });
                }
                self.spans.push(Span { end, style });
            }
        }
    }

    fn append(&mut self, other: &Rich) {
        for (text, style) in other.runs() {
            self.push(text, style);
        }
    }

    pub fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }

    /// 依序列出 (文字, 樣式)
    pub fn runs(&self) -> impl Iterator<Item = (&str, Style)> {
        let whole = (self.spans.is_empty() && !self.text.is_empty())
            .then_some((self.text.as_str(), Style::default()));
        let mut start = 0;
        whole.into_iter().chain(self.spans.iter().map(move |span| {
            let run = &self.text[start..span.end];
            start = span.end;
            (run, span.style)
        }))
    }

    fn trim_end(&mut self) {
        let len = self.text.trim_end().len();
        self.truncate(len);
    }

    fn truncate(&mut self, len: usize) {
        self.text.truncate(len);
        while let Some(last) = self.spans.last_mut() {
            if last.end <= len {
                break;
            }
            last.end = len;
            let start = self
                .spans
                .len()
                .checked_sub(2)
                .map_or(0, |i| self.spans[i].end);
            if start >= len {
                self.spans.pop();
            } else {
                break;
            }
        }
    }

    /// 切成前後兩段，`at` 必須在字元邊界上
    fn split_off(&mut self, at: usize) -> Rich {
        let mut tail = Rich::default();
        let mut start = 0;
        for (text, style) in self.runs() {
            let end = start + text.len();
            if end > at {
                tail.push(&text[at.saturating_sub(start)..], style);
            }
            start = end;
        }
        self.truncate(at);
        tail
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug)]
pub struct Cell {
    pub rich: Rich,
    /// 橫向合併的欄數
    pub span: usize,
    pub align: Align,
}

#[derive(Clone, Debug)]
pub enum BlockKind {
    /// `heading` 為 0 表示內文，1～6 是標題層級
    Text {
        rich: Rich,
        heading: u8,
    },
    Code(String),
    Row {
        cells: Vec<Cell>,
        /// 各欄寬度（以內文字級的 em 為單位）；同一個表格共用一份
        widths: Arc<[f32]>,
        header: bool,
        /// 表格的第一列（要畫上框線）
        first: bool,
    },
    /// `Document::images` 的索引
    Image(usize),
    Rule,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub kind: BlockKind,
    pub indent: u8,
    pub quote: u8,
    pub marker: String,
    pub align: Align,
    /// 接續上一塊（同一段被切開），中間不留空白
    pub cont: bool,
}

impl Block {
    fn new(kind: BlockKind) -> Self {
        Self {
            kind,
            indent: 0,
            quote: 0,
            marker: String::new(),
            align: Align::Left,
            cont: false,
        }
    }

    fn text(rich: Rich) -> Self {
        Self::new(BlockKind::Text { rich, heading: 0 })
    }

    fn text_len(&self) -> usize {
        match &self.kind {
            BlockKind::Text { rich, .. } => rich.text.len(),
            BlockKind::Code(text) => text.len(),
            BlockKind::Row { cells, .. } => cells.iter().map(|c| c.rich.text.len()).sum(),
            BlockKind::Image(_) | BlockKind::Rule => 0,
        }
    }
}

pub struct DocImage {
    /// 解碼失敗、格式不支援（例如 EMF）或沒有讀取時是 `None`，畫面顯示替代文字
    pub pixels: Option<egui::ColorImage>,
    /// 文件指定的顯示寬度（邏輯像素）
    pub width: Option<f32>,
    pub alt: String,
}

#[derive(Default)]
pub struct Document {
    pub blocks: Vec<Block>,
    pub links: Vec<String>,
    /// 文件內部連結的目標 → 區塊索引
    pub anchors: HashMap<String, usize>,
    pub images: Vec<DocImage>,
    /// 顯示用的格式名稱
    pub format: &'static str,
    /// 純文字與 Markdown 實際使用的編碼；Word 與 ODT 沒有編碼問題，是 `None`
    pub encoding: Option<&'static str>,
    pub char_count: usize,
    /// 純文字：行與行之間不留段落間距，保留原本的版面
    pub plain: bool,
    text_total: usize,
    overflow: bool,
    image_bytes: usize,
    image_keys: HashMap<String, usize>,
}

impl Document {
    fn push(&mut self, mut block: Block) {
        if self.overflow {
            return;
        }
        self.text_total += block.text_len();
        if self.text_total > MAX_TOTAL_TEXT || self.blocks.len() >= MAX_BLOCKS {
            self.overflow = true;
            return;
        }
        // 太長的內文與程式碼切成多塊
        loop {
            let tail = match &mut block.kind {
                BlockKind::Text { rich, .. } if rich.text.len() > MAX_BLOCK_TEXT * 2 => {
                    let at = split_position(&rich.text);
                    BlockKind::Text {
                        rich: rich.split_off(at),
                        heading: 0,
                    }
                }
                BlockKind::Code(text) if text.len() > MAX_BLOCK_TEXT * 2 => {
                    let at = split_position(text);
                    let tail = text.split_off(at);
                    if text.ends_with('\n') {
                        text.pop();
                    }
                    BlockKind::Code(tail)
                }
                _ => break,
            };
            let mut next = Block::new(tail);
            next.indent = block.indent;
            next.quote = block.quote;
            next.align = block.align;
            next.cont = true;
            self.blocks.push(std::mem::replace(&mut block, next));
        }
        self.blocks.push(block);
    }

    fn link(&mut self, target: &str) -> u32 {
        // 同一個目標連續出現（一段連結拆成多個樣式）時共用
        if self.links.last().map(String::as_str) != Some(target) {
            self.links.push(target.to_string());
        }
        (self.links.len() - 1) as u32
    }

    /// 加入一張圖片。`key` 相同的圖只解碼一次。
    fn add_image(
        &mut self,
        key: &str,
        width: Option<f32>,
        alt: &str,
        load: impl FnOnce() -> Option<Vec<u8>>,
    ) -> usize {
        if let Some(&index) = self.image_keys.get(key) {
            return index;
        }
        let allowed =
            self.image_keys.len() < MAX_IMAGES && self.image_bytes < MAX_IMAGE_TOTAL_BYTES;
        let pixels = allowed.then(load).flatten().and_then(|b| decode_image(&b));
        if let Some(image) = &pixels {
            self.image_bytes += image.pixels.len() * 4;
        }
        let mut clean = String::new();
        push_clean(&mut clean, alt);
        self.images.push(DocImage {
            pixels,
            width: width.filter(|w| w.is_finite() && *w >= 1.0),
            alt: clean,
        });
        let index = self.images.len() - 1;
        self.image_keys.insert(key.to_string(), index);
        index
    }

    /// 把一組區塊壓成一個儲存格的內容；裡面的圖片無法放進儲存格，另外回傳
    fn flatten(blocks: Vec<Block>) -> (Rich, Vec<Block>) {
        let mut rich = Rich::default();
        let mut images = Vec::new();
        for (i, block) in blocks.into_iter().enumerate() {
            if matches!(block.kind, BlockKind::Image(_)) {
                images.push(block);
                continue;
            }
            if i > 0 && !block.cont && !rich.text.is_empty() {
                rich.push("\n", Style::default());
            }
            if !block.marker.is_empty() {
                rich.push(&format!("{} ", block.marker), Style::default());
            }
            match &block.kind {
                BlockKind::Text { rich: r, .. } => rich.append(r),
                BlockKind::Code(text) => rich.push(text, Style::default()),
                BlockKind::Row { cells, .. } => {
                    for (n, cell) in cells.iter().enumerate() {
                        if n > 0 {
                            rich.push(" | ", Style::default());
                        }
                        rich.append(&cell.rich);
                    }
                }
                BlockKind::Image(_) | BlockKind::Rule => {}
            }
            if rich.text.len() > MAX_CELL_TEXT {
                let mut at = MAX_CELL_TEXT;
                while !rich.text.is_char_boundary(at) {
                    at -= 1;
                }
                rich.truncate(at);
                rich.push("…", Style::default());
                break;
            }
        }
        rich.trim_end();
        (rich, images)
    }

    /// 加入整個表格。`widths` 是空的時候依內容估計欄寬。
    fn push_table(&mut self, rows: Vec<TableRow>, mut widths: Vec<f32>, base: &Block) {
        let columns = rows
            .iter()
            .map(|r| r.cells.iter().map(|c| c.span).sum::<usize>())
            .max()
            .unwrap_or(0);
        if columns == 0 {
            return;
        }
        if widths.len() != columns || widths.iter().any(|w| !w.is_finite() || *w <= 0.0) {
            widths = vec![3.0; columns];
            for row in &rows {
                let mut column = 0;
                for cell in &row.cells {
                    if cell.span == 1 {
                        let em = cell
                            .rich
                            .text
                            .lines()
                            .map(text_width_em)
                            .fold(0.0, f32::max);
                        widths[column] = widths[column].max((em + 1.5).min(24.0));
                    }
                    column += cell.span;
                }
            }
        }
        let widths: Arc<[f32]> = widths.into();
        for (i, row) in rows.into_iter().enumerate() {
            let mut block = Block::new(BlockKind::Row {
                cells: row.cells,
                widths: widths.clone(),
                header: row.header,
                first: i == 0,
            });
            block.indent = base.indent;
            block.quote = base.quote;
            self.push(block);
            for mut image in row.images {
                image.indent = base.indent;
                image.quote = base.quote;
                self.push(image);
            }
        }
    }

    fn finish(mut self) -> Result<Self, String> {
        if self.overflow {
            return Err(TOO_LARGE.to_string());
        }
        self.char_count = self
            .texts()
            .map(|t| t.chars().filter(|c| !c.is_whitespace()).count())
            .sum();
        self.image_keys = HashMap::new();
        Ok(self)
    }

    fn texts(&self) -> impl Iterator<Item = &str> {
        self.blocks.iter().flat_map(|block| {
            let (one, cells): (Option<&str>, &[Cell]) = match &block.kind {
                BlockKind::Text { rich, .. } => (Some(&rich.text), &[]),
                BlockKind::Code(text) => (Some(text), &[]),
                BlockKind::Row { cells, .. } => (None, cells),
                _ => (None, &[]),
            };
            one.into_iter()
                .chain(cells.iter().map(|c| c.rich.text.as_str()))
                .chain(std::iter::once(block.marker.as_str()))
        })
    }

    /// 文件用到的非 ASCII 字元（用來決定要補載入哪些系統字型）
    pub fn charset(&self) -> HashSet<char> {
        let mut set = HashSet::new();
        for text in self.texts() {
            set.extend(text.chars().filter(|c| !c.is_ascii()));
        }
        set
    }

    pub fn has_bold(&self) -> bool {
        self.blocks.iter().any(|b| match &b.kind {
            BlockKind::Text { rich, heading } => {
                *heading > 0 || rich.spans.iter().any(|s| s.style.bold)
            }
            BlockKind::Row { cells, header, .. } => {
                *header
                    || cells
                        .iter()
                        .any(|c| c.rich.spans.iter().any(|s| s.style.bold))
            }
            _ => false,
        })
    }
}

struct TableRow {
    cells: Vec<Cell>,
    header: bool,
    images: Vec<Block>,
}

/// 在上限附近找適合切開的位置：優先換行，其次空白或句號，都沒有就切在字元邊界
fn split_position(text: &str) -> usize {
    let mut end = MAX_BLOCK_TEXT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let head = &text[..end];
    if let Some(i) = head.rfind('\n').filter(|i| *i > 0) {
        return i + 1;
    }
    head.char_indices()
        .rev()
        .take(2000)
        .find(|(_, c)| c.is_whitespace() || matches!(c, '。' | '！' | '？' | '」'))
        .map(|(i, c)| i + c.len_utf8())
        .filter(|i| *i > 0)
        .unwrap_or(end)
}

/// 粗估一行文字的寬度（全形 1em、半形約 0.55em）
pub fn text_width_em(text: &str) -> f32 {
    text.chars()
        .map(|c| if (c as u32) < 0x1100 { 0.55 } else { 1.0 })
        .sum()
}

/// 統一換行，並去掉畫不出來或會擾亂顯示的控制字元（字型沒有這些字，會變成方框）
fn push_clean(out: &mut String, text: &str) {
    out.reserve(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    out.push('\n');
                }
            }
            '\n' | '\t' => out.push(c),
            '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}' => out.push('\n'),
            '\0'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{ad}' => {}
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' => {}
            '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{e0000}'..='\u{e01ef}' => {}
            _ => out.push(c),
        }
    }
}

fn decode_image(bytes: &[u8]) -> Option<egui::ColorImage> {
    let image = std::panic::catch_unwind(|| crate::decode_dynamic(bytes))
        .ok()?
        .ok()?;
    let image = if image.width() > MAX_IMAGE_SIDE || image.height() > MAX_IMAGE_SIDE * 4 {
        image.resize(
            MAX_IMAGE_SIDE,
            MAX_IMAGE_SIDE * 2,
            image::imageops::FilterType::Triangle,
        )
    } else {
        image
    };
    let rgba = image.into_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    ))
}

/// Markdown 的圖片路徑 → 本機檔案。只接受相對路徑：
/// 絕對路徑與 `\\主機\分享` 不讀，避免文件誘使程式連到外部主機（會洩漏 Windows 登入資訊）。
fn local_image_path(base: &Path, target: &str) -> Option<PathBuf> {
    let target = target.split(['?', '#']).next().unwrap_or("");
    let decoded = percent_decode(target);
    if decoded.is_empty() || decoded.contains(':') {
        return None;
    }
    let relative = PathBuf::from(decoded.replace('\\', "/"));
    relative
        .components()
        .all(|c| {
            matches!(
                c,
                Component::Normal(_) | Component::CurDir | Component::ParentDir
            )
        })
        .then(|| base.join(relative))
        .filter(|p| p.is_file())
}

pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| bytes.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        if let Some(value) = hex {
            out.push(value);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn plain_text(text: &str) -> Document {
    /// 幾行合成一塊：太小區塊數爆增，太大則捲動時每幀排版的量變多
    const LINES_PER_BLOCK: usize = 20;
    let mut doc = Document {
        plain: true,
        ..Default::default()
    };
    let mut clean = String::new();
    push_clean(&mut clean, text);
    let mut chunk = String::new();
    let mut lines = 0;
    for line in clean.strip_suffix('\n').unwrap_or(&clean).split('\n') {
        if lines > 0 && (lines >= LINES_PER_BLOCK || chunk.len() + line.len() > MAX_BLOCK_TEXT) {
            doc.push(Block::text(Rich::plain(std::mem::take(&mut chunk))));
            lines = 0;
        }
        if lines > 0 {
            chunk.push('\n');
        }
        chunk.push_str(line);
        lines += 1;
    }
    doc.push(Block::text(Rich::plain(chunk)));
    doc
}

/// 讀取文件。先看檔頭判斷格式，副檔名只用來分辨純文字與 Markdown。
/// `forced` 是使用者指定的編碼名稱（`None` = 自動偵測）；`language_hint` 見 `encoding::decode`。
pub fn load(path: &Path, forced: Option<&str>, language_hint: u8) -> Result<Document, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut head = Vec::new();
    {
        use std::io::Read;
        std::fs::File::open(path)
            .and_then(|f| f.take(8).read_to_end(&mut head))
            .map_err(|e| format!("無法開啟檔案：{e}"))?;
    }
    if head.starts_with(b"PK\x03\x04") {
        let bytes = crate::read_file_limited_to(path, MAX_PACKAGE_BYTES)?;
        let mut package = package::Package::open(bytes)?;
        return if package.contains("content.xml") {
            odt::parse(&mut package)
        } else {
            docx::parse(&mut package)
        }?
        .finish();
    }
    if head == [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1] {
        let bytes = crate::read_file_limited_to(path, MAX_PACKAGE_BYTES)?;
        return doc97::parse(bytes)?.finish();
    }
    if head.starts_with(b"{\\rtf") {
        return Err(RTF.to_string());
    }
    if matches!(ext.as_str(), "docx" | "docm" | "odt") {
        return Err(DAMAGED.to_string());
    }
    let bytes = crate::read_file_limited_to(path, MAX_TEXT_BYTES)?;
    let (text, name) = encoding::decode(&bytes, forced, language_hint);
    drop(bytes);
    let mut doc = if matches!(ext.as_str(), "md" | "markdown") {
        let mut doc = markdown::parse(&text, path.parent().unwrap_or(Path::new(".")));
        doc.format = "Markdown";
        doc
    } else {
        let mut doc = plain_text(&text);
        doc.format = "TXT";
        doc
    };
    doc.encoding = Some(name);
    doc.finish()
}

#[cfg(test)]
mod tests;
