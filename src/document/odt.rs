//! ODT（OpenDocument 文字文件）→ 區塊

use std::collections::{HashMap, HashSet};

use roxmltree::Node;

use super::docx::format_number;
use super::markdown::bullet;
use super::package::{attr, child, elements, name, parse_xml, Package};
use super::{
    Align, Block, BlockKind, Cell, Document, Rich, Style, TableRow, DAMAGED, ENCRYPTED, MAX_DEPTH,
};

/// 重複次數屬性（空白、欄、列）的上限：試算表式的表格常宣告上千個空欄
const MAX_REPEAT: usize = 64;

#[derive(Clone, Default)]
struct TextStyle {
    parent: Option<String>,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    align: Option<Align>,
    /// 欄寬（em）
    column: Option<f32>,
}

#[derive(Clone, Default)]
struct Level {
    /// `None` = 項目符號
    format: Option<String>,
    prefix: String,
    suffix: String,
    start: u32,
    display: usize,
}

type ListStyles = HashMap<String, HashMap<usize, Level>>;

struct Reader<'p> {
    doc: Document,
    package: &'p mut Package,
    styles: HashMap<String, TextStyle>,
    lists: ListStyles,
    /// 目前所在的清單樣式與各層計數
    list_style: String,
    counters: Vec<u32>,
    /// 同一個清單樣式上次數到哪裡（「接續編號」用）
    last_count: HashMap<String, u32>,
    marker: String,
    notes: Vec<(String, Vec<Block>)>,
    images: Vec<usize>,
    /// 等目前這一段送出時才知道位置的書籤
    pending_anchors: Vec<String>,
    /// 走訪儲存格或文字方塊時，外層已經有幾個區塊（書籤指到外層的位置）
    outer_len: Option<usize>,
}

pub fn parse(package: &mut Package) -> Result<Document, String> {
    if let Some(manifest) = package.xml("META-INF/manifest.xml")? {
        // 有加密時 content.xml 是亂碼，先給出明確的訊息
        if manifest.contains("encryption-data") {
            return Err(ENCRYPTED.to_string());
        }
    }
    let content = package.xml("content.xml")?.ok_or(DAMAGED)?;
    let shared = package.xml("styles.xml")?;
    let mut styles = HashMap::new();
    let mut lists = HashMap::new();
    if let Some(xml) = &shared {
        read_styles(parse_xml(xml)?.root_element(), &mut styles, &mut lists);
    }
    let tree = parse_xml(&content)?;
    let root = tree.root_element();
    read_styles(root, &mut styles, &mut lists);
    let body = child(root, "body")
        .and_then(|b| child(b, "text"))
        .ok_or(DAMAGED)?;
    let mut reader = Reader {
        doc: Document {
            format: "ODT",
            ..Default::default()
        },
        package,
        styles,
        lists,
        list_style: String::new(),
        counters: Vec::new(),
        last_count: HashMap::new(),
        marker: String::new(),
        notes: Vec::new(),
        images: Vec::new(),
        pending_anchors: Vec::new(),
        outer_len: None,
    };
    reader.blocks(body, 0);
    let notes = std::mem::take(&mut reader.notes);
    if !notes.is_empty() {
        reader.doc.push(Block::new(BlockKind::Rule));
        for (i, (citation, mut blocks)) in notes.into_iter().enumerate() {
            if let Some(first) = blocks.first_mut() {
                first.marker = format!("[{citation}]");
            }
            let at = reader.doc.blocks.len();
            reader.doc.anchors.insert(format!("note:{}", i + 1), at);
            for mut block in blocks {
                block.indent = 1;
                reader.doc.push(block);
            }
        }
    }
    Ok(reader.doc)
}

/// ODF 的長度字串 → 邏輯像素（96 dpi）
fn length_px(value: &str) -> Option<f32> {
    let split = value.find(|c: char| c.is_ascii_alphabetic())?;
    let number: f32 = value[..split].parse().ok()?;
    let factor = match &value[split..] {
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "in" => 96.0,
        "pt" => 96.0 / 72.0,
        "pc" => 16.0,
        "px" => 1.0,
        _ => return None,
    };
    Some(number * factor)
}

fn read_styles(root: Node, styles: &mut HashMap<String, TextStyle>, lists: &mut ListStyles) {
    let groups = elements(root)
        .filter(|n| matches!(name(*n), "styles" | "automatic-styles"))
        .flat_map(elements);
    for node in groups {
        // `style:name`、`style:display-name` 的本地名稱不同，不會混淆
        let Some(id) = attr(node, "name") else {
            continue;
        };
        match name(node) {
            "style" => {
                let mut style = TextStyle {
                    parent: attr(node, "parent-style-name").map(str::to_string),
                    ..Default::default()
                };
                if let Some(text) = child(node, "text-properties") {
                    style.bold = attr(text, "font-weight")
                        .map(|v| v == "bold" || v.parse::<u32>().is_ok_and(|w| w >= 600));
                    style.italic = attr(text, "font-style").map(|v| v != "normal");
                    style.underline = attr(text, "text-underline-style").map(|v| v != "none");
                    style.strike = attr(text, "text-line-through-style").map(|v| v != "none");
                }
                if let Some(paragraph) = child(node, "paragraph-properties") {
                    style.align = attr(paragraph, "text-align").map(|v| match v {
                        "center" => Align::Center,
                        "end" | "right" => Align::Right,
                        _ => Align::Left,
                    });
                }
                style.column = child(node, "table-column-properties")
                    .and_then(|n| attr(n, "column-width"))
                    .and_then(length_px)
                    .map(|px| px / 15.0);
                styles.insert(id.to_string(), style);
            }
            "list-style" => {
                let mut levels = HashMap::new();
                for level in elements(node) {
                    let Some(index) = attr(level, "level").and_then(|v| v.parse().ok()) else {
                        continue;
                    };
                    let number = name(level) == "list-level-style-number";
                    levels.insert(
                        index,
                        Level {
                            format: number
                                .then(|| attr(level, "num-format").unwrap_or("").to_string()),
                            prefix: attr(level, "num-prefix").unwrap_or("").to_string(),
                            suffix: attr(level, "num-suffix").unwrap_or("").to_string(),
                            start: attr(level, "start-value")
                                .and_then(|v| v.parse().ok())
                                .unwrap_or(1),
                            display: attr(level, "display-levels")
                                .and_then(|v| v.parse().ok())
                                .unwrap_or(1),
                        },
                    );
                }
                lists.insert(id.to_string(), levels);
            }
            _ => {}
        }
    }
}

fn repeat(node: Node, key: &str) -> usize {
    attr(node, key)
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, MAX_REPEAT)
}

impl Reader<'_> {
    fn inherited<T>(&self, id: &str, pick: impl Fn(&TextStyle) -> Option<T>) -> Option<T> {
        let mut seen = HashSet::new();
        let mut current = Some(id);
        while let Some(id) = current {
            if !seen.insert(id) {
                return None;
            }
            let style = self.styles.get(id)?;
            if let Some(value) = pick(style) {
                return Some(value);
            }
            current = style.parent.as_deref();
        }
        None
    }

    fn apply(&self, node: Node, mut style: Style) -> Style {
        if let Some(id) = attr(node, "style-name") {
            style.bold = self.inherited(id, |s| s.bold).unwrap_or(style.bold);
            style.italic = self.inherited(id, |s| s.italic).unwrap_or(style.italic);
            style.underline = self
                .inherited(id, |s| s.underline)
                .unwrap_or(style.underline);
            style.strike = self.inherited(id, |s| s.strike).unwrap_or(style.strike);
        }
        style
    }

    fn blocks(&mut self, node: Node, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for n in elements(node) {
            if self.doc.overflow {
                return;
            }
            match name(n) {
                "p" => self.paragraph(n, 0, depth),
                "h" => {
                    let level = attr(n, "outline-level")
                        .and_then(|v| v.parse::<u8>().ok())
                        .unwrap_or(1)
                        .clamp(1, 6);
                    self.paragraph(n, level, depth);
                }
                "list" => self.list(n, depth),
                "table" => self.table(n, depth),
                "tracked-changes" | "sequence-decls" | "variable-decls" | "forms" => {}
                "table-of-content-source" | "alphabetical-index-source" => {}
                "frame" => {
                    self.frame(n, depth);
                    self.push_images(Align::Left);
                }
                _ => self.blocks(n, depth + 1),
            }
        }
    }

    fn push_images(&mut self, align: Align) {
        for index in std::mem::take(&mut self.images) {
            let mut block = Block::new(BlockKind::Image(index));
            block.align = align;
            block.indent = self.counters.len().min(12) as u8;
            self.doc.push(block);
        }
    }

    fn paragraph(&mut self, node: Node, heading: u8, depth: usize) {
        let align = attr(node, "style-name")
            .and_then(|id| self.inherited(id, |s| s.align))
            .unwrap_or_default();
        let marker = std::mem::take(&mut self.marker);
        let style = self.apply(node, Style::default());
        let mut rich = Rich::default();
        let outer = std::mem::take(&mut self.doc.blocks);
        // 文字方塊的內容會放進 doc.blocks，先借走外層的清單，之後接在這一段後面
        self.inline(node, style, &mut rich, depth);
        let boxes = std::mem::replace(&mut self.doc.blocks, outer);
        let at = self.outer_len.unwrap_or(self.doc.blocks.len());
        for id in std::mem::take(&mut self.pending_anchors) {
            self.doc.anchors.insert(id, at);
        }
        rich.trim_end();
        if !rich.is_blank() || (self.images.is_empty() && boxes.is_empty()) {
            let mut block = Block::new(BlockKind::Text { rich, heading });
            block.align = align;
            block.marker = marker;
            block.indent = self.counters.len().min(12) as u8;
            self.doc.push(block);
        }
        self.push_images(align);
        for block in boxes {
            self.doc.push(block);
        }
    }

    /// 連續空白等於一個空白，開頭的空白略過（ODF 用 `<text:s/>` 表示真正的多個空白）
    fn collapse(rich: &mut Rich, text: &str, style: Style) {
        let mut out = String::with_capacity(text.len());
        let mut last_space = rich.text.is_empty() || rich.text.ends_with([' ', '\n', '\t']);
        for c in text.chars() {
            if matches!(c, ' ' | '\t' | '\n' | '\r') {
                if !last_space {
                    out.push(' ');
                }
                last_space = true;
            } else {
                out.push(c);
                last_space = false;
            }
        }
        rich.push(&out, style);
    }

    fn inline(&mut self, node: Node, style: Style, rich: &mut Rich, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for n in node.children() {
            if n.is_text() {
                Self::collapse(rich, n.text().unwrap_or(""), style);
                continue;
            }
            if !n.is_element() {
                continue;
            }
            match name(n) {
                "span" => {
                    let style = self.apply(n, style);
                    self.inline(n, style, rich, depth + 1);
                }
                "s" => rich.push(&" ".repeat(repeat(n, "c")), style),
                "tab" => rich.push("\t", style),
                "line-break" => rich.push("\n", style),
                "a" => {
                    let mut style = style;
                    if let Some(href) = attr(n, "href") {
                        style.link = Some(self.doc.link(href));
                    }
                    self.inline(n, style, rich, depth + 1);
                }
                "bookmark" | "bookmark-start" => {
                    self.pending_anchors
                        .extend(attr(n, "name").map(str::to_string));
                }
                "note" => {
                    let citation = child(n, "note-citation")
                        .and_then(|c| c.text())
                        .unwrap_or("*")
                        .to_string();
                    let blocks = child(n, "note-body")
                        .map(|body| self.nested(body, depth + 1))
                        .unwrap_or_default();
                    self.notes.push((citation.clone(), blocks));
                    let mut style = style;
                    style.link = Some(self.doc.link(&format!("#note:{}", self.notes.len())));
                    rich.push(&format!("[{citation}]"), style);
                }
                "frame" => self.frame(n, depth),
                "ruby" => {
                    if let Some(base) = child(n, "ruby-base") {
                        self.inline(base, style, rich, depth + 1);
                    }
                    if let Some(text) = child(n, "ruby-text") {
                        rich.push("(", style);
                        self.inline(text, style, rich, depth + 1);
                        rich.push(")", style);
                    }
                }
                "annotation" | "annotation-end" => {}
                _ => self.inline(n, style, rich, depth + 1),
            }
        }
    }

    fn frame(&mut self, node: Node, depth: usize) {
        let width = attr(node, "width").and_then(length_px);
        let alt = child(node, "desc")
            .or_else(|| child(node, "title"))
            .and_then(|n| n.text())
            .unwrap_or("");
        // 同一個框可能附上多種格式的同一張圖，取第一個解得開的
        let mut fallback = None;
        for image in elements(node).filter(|n| name(*n) == "image") {
            let Some(href) = attr(image, "href") else {
                continue;
            };
            let path = href.trim_start_matches("./").to_string();
            if !self.package.contains(&path) {
                continue; // 外部圖片不讀取
            }
            let package = &mut *self.package;
            let index = self
                .doc
                .add_image(&format!("{path}|{width:?}"), width, alt, || {
                    package.media(&path)
                });
            if self.doc.images[index].pixels.is_some() {
                self.images.push(index);
                return;
            }
            fallback.get_or_insert(index);
        }
        self.images.extend(fallback);
        if let Some(text_box) = child(node, "text-box") {
            let images = std::mem::take(&mut self.images);
            self.blocks(text_box, depth + 1);
            self.images = images;
        }
    }

    fn nested(&mut self, node: Node, depth: usize) -> Vec<Block> {
        let blocks = std::mem::take(&mut self.doc.blocks);
        let outer_len = self.outer_len;
        self.outer_len.get_or_insert(blocks.len());
        let images = std::mem::take(&mut self.images);
        let counters = std::mem::take(&mut self.counters);
        let marker = std::mem::take(&mut self.marker);
        self.blocks(node, depth);
        self.outer_len = outer_len;
        self.marker = marker;
        self.counters = counters;
        self.images = images;
        std::mem::replace(&mut self.doc.blocks, blocks)
    }

    fn list(&mut self, node: Node, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        let outer_style = self.list_style.clone();
        if let Some(id) = attr(node, "style-name") {
            self.list_style = id.to_string();
        }
        let level = self.counters.len() + 1;
        let settings = self
            .lists
            .get(&self.list_style)
            .and_then(|l| l.get(&level))
            .cloned()
            .unwrap_or_default();
        let key = format!("{}/{level}", self.list_style);
        let continued = attr(node, "continue-numbering") == Some("true")
            || attr(node, "continue-list").is_some();
        let start = settings.start.max(1) - 1;
        self.counters.push(if continued {
            self.last_count.get(&key).copied().unwrap_or(start)
        } else {
            start
        });
        for item in elements(node) {
            match name(item) {
                "list-item" => {
                    let next = attr(item, "start-value")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(self.counters[level - 1].saturating_add(1));
                    self.counters[level - 1] = next;
                    self.marker = self.list_marker(level, &settings);
                    self.blocks(item, depth + 1);
                    self.marker.clear();
                }
                "list-header" => self.blocks(item, depth + 1),
                _ => {}
            }
        }
        if let Some(count) = self.counters.pop() {
            self.last_count.insert(key, count);
        }
        self.list_style = outer_style;
    }

    fn list_marker(&self, level: usize, settings: &Level) -> String {
        let Some(format) = &settings.format else {
            return bullet(level).to_string();
        };
        if format.is_empty() {
            return String::new();
        }
        let first = level.saturating_sub(settings.display.max(1)) + 1;
        let numbers: Vec<String> = (first..=level)
            .map(|l| {
                let format = self
                    .lists
                    .get(&self.list_style)
                    .and_then(|s| s.get(&l))
                    .and_then(|s| s.format.as_deref())
                    .unwrap_or("1");
                format_number(self.counters[l - 1], format)
            })
            .collect();
        format!(
            "{}{}{}",
            settings.prefix,
            numbers.join("."),
            settings.suffix
        )
    }

    fn table(&mut self, node: Node, depth: usize) {
        let mut widths = Vec::new();
        for column in node
            .descendants()
            .filter(|n| name(*n) == "table-column")
            .take(1024)
        {
            let width = attr(column, "style-name")
                .and_then(|id| self.styles.get(id))
                .and_then(|s| s.column)
                .unwrap_or(0.0);
            widths.extend(std::iter::repeat_n(
                width,
                repeat(column, "number-columns-repeated"),
            ));
        }
        let mut rows = Vec::new();
        self.table_rows(node, false, depth, &mut rows);
        let mut base = Block::new(BlockKind::Rule);
        base.indent = self.counters.len().min(12) as u8;
        self.doc.push_table(rows, widths, &base);
    }

    fn table_rows(&mut self, node: Node, header: bool, depth: usize, rows: &mut Vec<TableRow>) {
        if depth > MAX_DEPTH {
            return;
        }
        for n in elements(node) {
            match name(n) {
                "table-header-rows" => self.table_rows(n, true, depth + 1, rows),
                "table-rows" | "table-row-group" => self.table_rows(n, header, depth + 1, rows),
                "table-row" => {
                    let mut row = TableRow {
                        cells: Vec::new(),
                        header,
                        images: Vec::new(),
                    };
                    // 橫向合併的格子後面會跟著被蓋住的 covered 格，這裡記還剩幾格沒抵掉
                    let mut spanned = 0;
                    for cell in elements(n) {
                        match name(cell) {
                            "table-cell" => {}
                            // 被橫向合併蓋住的格子由合併的那一格佔位；直向合併的要留空格
                            "covered-table-cell" => {
                                let count = repeat(cell, "number-columns-repeated");
                                let used = count.min(spanned);
                                spanned -= used;
                                row.cells.extend((used..count).map(|_| Cell {
                                    rich: Rich::default(),
                                    span: 1,
                                    align: Align::Left,
                                }));
                                continue;
                            }
                            _ => continue,
                        }
                        let span = repeat(cell, "number-columns-spanned");
                        spanned = span - 1;
                        let blocks = self.nested(cell, depth + 1);
                        let align = blocks.first().map(|b| b.align).unwrap_or_default();
                        let (rich, images) = Document::flatten(blocks);
                        row.images.extend(images);
                        for _ in 0..repeat(cell, "number-columns-repeated") {
                            row.cells.push(Cell {
                                rich: rich.clone(),
                                span,
                                align,
                            });
                        }
                    }
                    rows.push(row);
                }
                _ => {}
            }
            if self.doc.overflow {
                return;
            }
        }
    }
}
