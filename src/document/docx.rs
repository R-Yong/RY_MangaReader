//! DOCX（Office Open XML）→ 區塊
//!
//! 顯示內文、標題、粗斜體、底線、刪除線、清單編號、表格、連結、圖片與註腳。
//! 不處理頁首頁尾、浮動版面、字級與顏色：這裡是閱讀器，不重現列印版面。

use std::collections::{HashMap, HashSet};

use roxmltree::Node;

use super::markdown::bullet;
use super::package::{attr, child, elements, name, parse_xml, Package};
use super::{Align, Block, BlockKind, Cell, Document, Rich, Style, TableRow, DAMAGED, MAX_DEPTH};

#[derive(Clone, Default)]
struct ParaStyle {
    based_on: Option<String>,
    heading: Option<u8>,
    bold: Option<bool>,
    italic: Option<bool>,
    align: Option<Align>,
    num: Option<(String, usize)>,
}

#[derive(Clone, Default)]
struct Level {
    format: String,
    text: String,
    start: u32,
}

#[derive(Default)]
struct Numbering {
    /// abstractNumId → 各層
    levels: HashMap<String, HashMap<usize, Level>>,
    /// numId → (abstractNumId, 是否自己重新編號)
    nums: HashMap<String, (String, bool)>,
}

struct Reader<'p> {
    doc: Document,
    package: &'p mut Package,
    dir: String,
    rels: HashMap<String, (String, bool)>,
    styles: HashMap<String, ParaStyle>,
    numbering: Numbering,
    counters: HashMap<String, [u32; 9]>,
    /// 註腳與章節附註的出現順序：(是否為章節附註, id)
    notes: Vec<(bool, String)>,
    /// 目前段落裡的圖片，段落文字送出後再放
    images: Vec<usize>,
    in_note: bool,
    /// 走訪儲存格或文字方塊時，外層已經有幾個區塊（書籤指到外層的位置）
    outer_len: Option<usize>,
}

pub fn parse(package: &mut Package) -> Result<Document, String> {
    let main = main_part(package)?;
    let xml = package.xml(&main)?.ok_or(DAMAGED)?;
    let (dir, file) = main.rsplit_once('/').unwrap_or(("", &main));
    let rels = read_rels(package, &join(dir, &format!("_rels/{file}.rels")))?;
    let styles = match package.xml(&join(dir, "styles.xml"))? {
        Some(xml) => read_styles(parse_xml(&xml)?.root_element()),
        None => HashMap::new(),
    };
    let numbering = match package.xml(&join(dir, "numbering.xml"))? {
        Some(xml) => read_numbering(parse_xml(&xml)?.root_element()),
        None => Numbering::default(),
    };
    let tree = parse_xml(&xml)?;
    let body = child(tree.root_element(), "body").ok_or(DAMAGED)?;
    let mut reader = Reader {
        doc: Document {
            format: "DOCX",
            ..Default::default()
        },
        dir: dir.to_string(),
        package,
        rels,
        styles,
        numbering,
        counters: HashMap::new(),
        notes: Vec::new(),
        images: Vec::new(),
        in_note: false,
        outer_len: None,
    };
    reader.blocks(body, 0);
    reader.append_notes()?;
    Ok(reader.doc)
}

fn join(dir: &str, file: &str) -> String {
    if dir.is_empty() {
        file.to_string()
    } else {
        format!("{dir}/{file}")
    }
}

/// 關聯目標 → 封包內的路徑（處理 `/` 開頭與 `..`）
fn resolve(dir: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        dir.split('/').filter(|p| !p.is_empty()).collect()
    };
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

fn main_part(package: &mut Package) -> Result<String, String> {
    if package.contains("word/document.xml") {
        return Ok("word/document.xml".to_string());
    }
    let xml = package.xml("_rels/.rels")?.ok_or(DAMAGED)?;
    let tree = parse_xml(&xml)?;
    let target = elements(tree.root_element())
        .find(|n| attr(*n, "Type").is_some_and(|t| t.ends_with("/officeDocument")))
        .and_then(|n| attr(n, "Target"))
        .ok_or(DAMAGED)?;
    Ok(resolve("", target))
}

fn read_rels(package: &mut Package, path: &str) -> Result<HashMap<String, (String, bool)>, String> {
    let Some(xml) = package.xml(path)? else {
        return Ok(HashMap::new());
    };
    let tree = parse_xml(&xml)?;
    Ok(elements(tree.root_element())
        .filter_map(|n| {
            let external = attr(n, "TargetMode") == Some("External");
            Some((
                attr(n, "Id")?.to_string(),
                (attr(n, "Target")?.to_string(), external),
            ))
        })
        .collect())
}

/// `<w:b/>` 這類開關：沒有 val 就是開
fn toggle(parent: Node, key: &str) -> Option<bool> {
    child(parent, key).map(|n| !matches!(attr(n, "val"), Some("0" | "false" | "off" | "none")))
}

fn read_align(ppr: Node) -> Option<Align> {
    match attr(child(ppr, "jc")?, "val")? {
        "center" => Some(Align::Center),
        "right" | "end" => Some(Align::Right),
        _ => Some(Align::Left),
    }
}

fn read_num(ppr: Node) -> Option<(String, usize)> {
    let num = child(ppr, "numPr")?;
    let id = child(num, "numId").and_then(|n| attr(n, "val"))?;
    let level = child(num, "ilvl")
        .and_then(|n| attr(n, "val"))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    Some((id.to_string(), usize::min(level, 8)))
}

fn read_styles(root: Node) -> HashMap<String, ParaStyle> {
    let mut out = HashMap::new();
    for node in elements(root).filter(|n| name(*n) == "style") {
        let Some(id) = attr(node, "styleId") else {
            continue;
        };
        let mut style = ParaStyle {
            based_on: child(node, "basedOn")
                .and_then(|n| attr(n, "val"))
                .map(str::to_string),
            ..Default::default()
        };
        if let Some(ppr) = child(node, "pPr") {
            style.heading = read_outline(ppr);
            style.align = read_align(ppr);
            style.num = read_num(ppr);
        }
        if let Some(rpr) = child(node, "rPr") {
            style.bold = toggle(rpr, "b");
            style.italic = toggle(rpr, "i");
        }
        // 內建樣式名稱固定是英文，不受 Word 介面語言影響
        let label = child(node, "name")
            .and_then(|n| attr(n, "val"))
            .unwrap_or("")
            .to_ascii_lowercase();
        if label == "title" {
            style.heading = Some(1);
        } else if let Some(n) = label
            .strip_prefix("heading ")
            .and_then(|n| n.parse::<u8>().ok())
        {
            style.heading = Some(n.clamp(1, 6));
        }
        out.insert(id.to_string(), style);
    }
    out
}

fn read_outline(ppr: Node) -> Option<u8> {
    let level: u8 = attr(child(ppr, "outlineLvl")?, "val")?.parse().ok()?;
    // 9 = 內文
    Some(if level >= 9 { 0 } else { (level + 1).min(6) })
}

fn read_numbering(root: Node) -> Numbering {
    let mut out = Numbering::default();
    for node in elements(root) {
        match name(node) {
            "abstractNum" => {
                let Some(id) = attr(node, "abstractNumId") else {
                    continue;
                };
                let mut levels = HashMap::new();
                for level in elements(node).filter(|n| name(*n) == "lvl") {
                    let value = |key| child(level, key).and_then(|n| attr(n, "val"));
                    let Some(index) = attr(level, "ilvl").and_then(|v| v.parse().ok()) else {
                        continue;
                    };
                    levels.insert(
                        index,
                        Level {
                            format: value("numFmt").unwrap_or("decimal").to_string(),
                            text: value("lvlText").unwrap_or("").to_string(),
                            start: value("start").and_then(|v| v.parse().ok()).unwrap_or(1),
                        },
                    );
                }
                out.levels.insert(id.to_string(), levels);
            }
            "num" => {
                let (Some(id), Some(target)) = (
                    attr(node, "numId"),
                    child(node, "abstractNumId").and_then(|n| attr(n, "val")),
                ) else {
                    continue;
                };
                let restarts = child(node, "lvlOverride").is_some();
                out.nums
                    .insert(id.to_string(), (target.to_string(), restarts));
            }
            _ => {}
        }
    }
    out
}

impl Reader<'_> {
    /// 樣式的某個屬性，沒有設定就往上找它所根據的樣式
    fn inherited<T>(&self, id: &str, pick: impl Fn(&ParaStyle) -> Option<T>) -> Option<T> {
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
            current = style.based_on.as_deref();
        }
        None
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
                "p" => self.paragraph(n, depth),
                "tbl" => self.table(n, depth),
                "sdt" => {
                    if let Some(content) = child(n, "sdtContent") {
                        self.blocks(content, depth + 1);
                    }
                }
                "bookmarkStart" => self.bookmark(n),
                "ins" | "moveTo" | "customXml" | "smartTag" => self.blocks(n, depth + 1),
                "AlternateContent" => {
                    if let Some(n) = child(n, "Choice").or_else(|| child(n, "Fallback")) {
                        self.blocks(n, depth + 1);
                    }
                }
                _ => {}
            }
        }
    }

    fn bookmark(&mut self, node: Node) {
        if let Some(id) = attr(node, "name") {
            let at = self.outer_len.unwrap_or(self.doc.blocks.len());
            self.doc.anchors.entry(id.to_string()).or_insert(at);
        }
    }

    fn paragraph(&mut self, node: Node, depth: usize) {
        let ppr = child(node, "pPr");
        let style_id = ppr
            .and_then(|p| child(p, "pStyle"))
            .and_then(|n| attr(n, "val"))
            .unwrap_or("")
            .to_string();
        let heading = ppr
            .and_then(read_outline)
            .or_else(|| self.inherited(&style_id, |s| s.heading))
            .unwrap_or(0);
        let align = ppr
            .and_then(read_align)
            .or_else(|| self.inherited(&style_id, |s| s.align))
            .unwrap_or_default();
        let num = ppr
            .and_then(read_num)
            .or_else(|| self.inherited(&style_id, |s| s.num.clone()));
        let base = Style {
            bold: self.inherited(&style_id, |s| s.bold).unwrap_or(false),
            italic: self.inherited(&style_id, |s| s.italic).unwrap_or(false),
            ..Default::default()
        };

        let mut rich = Rich::default();
        let mut boxes = Vec::new();
        self.inline(node, base, &mut rich, &mut boxes, depth);
        let images = std::mem::take(&mut self.images);
        let (marker, indent) = match num {
            Some((id, level)) if id != "0" && !rich.is_blank() => {
                (self.number(&id, level).unwrap_or_default(), level as u8 + 1)
            }
            _ => (String::new(), 0),
        };
        // 只有圖片的段落不必再多一行空白；真正的空白段落保留，維持原本的段落間隔
        if !rich.is_blank() || (images.is_empty() && boxes.is_empty()) {
            let mut block = Block::text(Rich::default());
            if heading > 0 && !marker.is_empty() {
                let mut numbered = Rich::default();
                numbered.push(&format!("{marker} "), base);
                numbered.append(&rich);
                rich = numbered;
            } else {
                block.marker = marker;
                block.indent = indent;
            }
            rich.trim_end();
            block.align = align;
            block.kind = BlockKind::Text { rich, heading };
            self.doc.push(block);
        }
        for index in images {
            let mut block = Block::new(BlockKind::Image(index));
            block.align = align;
            block.indent = indent;
            self.doc.push(block);
        }
        for block in boxes {
            self.doc.push(block);
        }
    }

    /// 段落內的文字。`boxes` 收集文字方塊的內容，放在這一段之後。
    fn inline(
        &mut self,
        node: Node,
        style: Style,
        rich: &mut Rich,
        boxes: &mut Vec<Block>,
        depth: usize,
    ) {
        if depth > MAX_DEPTH {
            return;
        }
        for n in elements(node) {
            match name(n) {
                "r" => {
                    let mut run = style;
                    if let Some(rpr) = child(n, "rPr") {
                        if toggle(rpr, "vanish") == Some(true) {
                            continue;
                        }
                        run.bold = toggle(rpr, "b").unwrap_or(run.bold);
                        run.italic = toggle(rpr, "i").unwrap_or(run.italic);
                        run.underline = toggle(rpr, "u").unwrap_or(run.underline);
                        run.strike = toggle(rpr, "strike")
                            .or_else(|| toggle(rpr, "dstrike"))
                            .unwrap_or(run.strike);
                    }
                    self.inline(n, run, rich, boxes, depth + 1);
                }
                "t" => {
                    for text in n.children().filter_map(|c| c.text()) {
                        rich.push(text, style);
                    }
                }
                "tab" | "ptab" => rich.push("\t", style),
                "br" | "cr" => rich.push("\n", style),
                "noBreakHyphen" => rich.push("-", style),
                "sym" => {
                    // 符號字型的私人造字區無法對應到一般字型，用項目符號代替
                    let c = attr(n, "char")
                        .and_then(|v| u32::from_str_radix(v, 16).ok())
                        .and_then(char::from_u32)
                        .filter(|c| !('\u{e000}'..='\u{f8ff}').contains(c))
                        .unwrap_or('•');
                    rich.push(c.encode_utf8(&mut [0; 4]), style);
                }
                "hyperlink" => {
                    let target = attr(n, "id")
                        .and_then(|id| self.rels.get(id))
                        .map(|(target, _)| target.clone())
                        .or_else(|| attr(n, "anchor").map(|a| format!("#{a}")));
                    let mut run = style;
                    if let Some(target) = target {
                        run.link = Some(self.doc.link(&target));
                    }
                    self.inline(n, run, rich, boxes, depth + 1);
                }
                "bookmarkStart" => self.bookmark(n),
                "footnoteReference" | "endnoteReference" if !self.in_note => {
                    if let Some(id) = attr(n, "id") {
                        self.notes
                            .push((name(n) == "endnoteReference", id.to_string()));
                        let number = self.notes.len();
                        let mut run = style;
                        run.link = Some(self.doc.link(&format!("#note:{number}")));
                        rich.push(&format!("[{number}]"), run);
                    }
                }
                "drawing" | "pict" | "object" => self.drawing(n, boxes, depth),
                "AlternateContent" => {
                    if let Some(n) = child(n, "Choice").or_else(|| child(n, "Fallback")) {
                        self.inline(n, style, rich, boxes, depth + 1);
                    }
                }
                "ruby" => {
                    // 注音 / 假名：本文後面用括號附上讀音
                    if let Some(base) = child(n, "rubyBase") {
                        self.inline(base, style, rich, boxes, depth + 1);
                    }
                    if let Some(rt) = child(n, "rt") {
                        rich.push("(", style);
                        self.inline(rt, style, rich, boxes, depth + 1);
                        rich.push(")", style);
                    }
                }
                // 已刪除的修訂、屬性與欄位代碼不顯示
                "del" | "moveFrom" | "pPr" | "rPr" | "instrText" | "delText" => {}
                _ => self.inline(n, style, rich, boxes, depth + 1),
            }
        }
    }

    fn drawing(&mut self, node: Node, boxes: &mut Vec<Block>, depth: usize) {
        // 寬度單位 EMU：914400 = 1 吋 = 96 px
        let width = node
            .descendants()
            .find(|n| name(*n) == "extent")
            .and_then(|n| attr(n, "cx"))
            .and_then(|v| v.parse::<f32>().ok())
            .map(|v| v / 9525.0);
        let alt = node
            .descendants()
            .find(|n| name(*n) == "docPr")
            .and_then(|n| attr(n, "descr"))
            .unwrap_or("");
        let ids: Vec<&str> = node
            .descendants()
            // 文字方塊裡的圖片由下面走訪文字方塊時處理
            .filter(|n| {
                !n.ancestors()
                    .take_while(|a| *a != node)
                    .any(|a| name(a) == "txbxContent")
            })
            .filter_map(|n| match name(n) {
                "blip" => attr(n, "embed"),
                "imagedata" => attr(n, "id"),
                _ => None,
            })
            .collect();
        for id in ids {
            let Some((target, external)) = self.rels.get(id) else {
                continue;
            };
            // 外部圖片不讀取，避免開文件就連到外部主機
            if *external {
                continue;
            }
            let path = resolve(&self.dir, target);
            let package = &mut *self.package;
            let key = format!("{path}|{width:?}");
            let index = self
                .doc
                .add_image(&key, width, alt, || package.media(&path));
            self.images.push(index);
        }
        if let Some(content) = node.descendants().find(|n| name(*n) == "txbxContent") {
            let outer_images = std::mem::take(&mut self.images);
            let inner = self.nested(content, depth + 1);
            self.images = outer_images;
            boxes.extend(inner);
        }
    }

    /// 走訪一段內容，但把產生的區塊收回來而不是放進文件（儲存格、文字方塊）
    fn nested(&mut self, node: Node, depth: usize) -> Vec<Block> {
        let outer = std::mem::take(&mut self.doc.blocks);
        let outer_len = self.outer_len;
        self.outer_len.get_or_insert(outer.len());
        self.blocks(node, depth);
        self.outer_len = outer_len;
        std::mem::replace(&mut self.doc.blocks, outer)
    }

    fn table(&mut self, node: Node, depth: usize) {
        // 欄寬單位是 1/20 點；以 11 點的內文換算成 em
        let widths: Vec<f32> = child(node, "tblGrid")
            .map(|grid| {
                elements(grid)
                    .filter(|n| name(*n) == "gridCol")
                    .map(|n| {
                        attr(n, "w")
                            .and_then(|v| v.parse::<f32>().ok())
                            .unwrap_or(0.0)
                            / 220.0
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut rows = Vec::new();
        self.table_rows(node, depth, &mut rows);
        self.doc
            .push_table(rows, widths, &Block::new(BlockKind::Rule));
    }

    fn table_rows(&mut self, node: Node, depth: usize, rows: &mut Vec<TableRow>) {
        if depth > MAX_DEPTH {
            return;
        }
        for tr in elements(node) {
            match name(tr) {
                "tr" => {}
                "sdt" | "sdtContent" | "ins" | "customXml" => {
                    self.table_rows(tr, depth + 1, rows);
                    continue;
                }
                _ => continue,
            }
            let header = child(tr, "trPr").and_then(|p| toggle(p, "tblHeader")) == Some(true);
            let mut row = TableRow {
                cells: Vec::new(),
                header,
                images: Vec::new(),
            };
            self.table_cells(tr, depth + 1, &mut row);
            rows.push(row);
            if self.doc.overflow {
                return;
            }
        }
    }

    fn table_cells(&mut self, node: Node, depth: usize, row: &mut TableRow) {
        if depth > MAX_DEPTH {
            return;
        }
        for tc in elements(node) {
            match name(tc) {
                "tc" => {}
                "sdt" | "sdtContent" | "customXml" => {
                    self.table_cells(tc, depth + 1, row);
                    continue;
                }
                _ => continue,
            }
            let props = child(tc, "tcPr");
            let span = props
                .and_then(|p| child(p, "gridSpan"))
                .and_then(|n| attr(n, "val"))
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(1)
                .clamp(1, 64);
            let blocks = self.nested(tc, depth + 1);
            let align = blocks.first().map(|b| b.align).unwrap_or_default();
            let (rich, images) = Document::flatten(blocks);
            row.images.extend(images);
            row.cells.push(Cell { rich, span, align });
        }
    }

    /// 這個清單項目的編號文字，同時把計數往前推
    fn number(&mut self, num_id: &str, level: usize) -> Option<String> {
        let (abstract_id, restarts) = self.numbering.nums.get(num_id)?;
        let levels = self.numbering.levels.get(abstract_id)?;
        let key = if *restarts {
            format!("n{num_id}")
        } else {
            format!("a{abstract_id}")
        };
        let counters = self.counters.entry(key).or_insert([0; 9]);
        let start = |i: usize| levels.get(&i).map_or(1, |l| l.start);
        counters[level] = if counters[level] == 0 {
            start(level).max(1)
        } else {
            counters[level].saturating_add(1)
        };
        counters[level + 1..].fill(0);
        let current = levels.get(&level)?;
        match current.format.as_str() {
            "bullet" => return Some(bullet(level + 1).to_string()),
            "none" => return Some(String::new()),
            _ => {}
        }
        let mut text = current.text.clone();
        for (i, &counter) in counters.iter().enumerate().take(level + 1) {
            let token = format!("%{}", i + 1);
            if text.contains(&token) {
                let format = levels.get(&i).map_or("decimal", |l| l.format.as_str());
                let value = if counter == 0 { start(i) } else { counter };
                text = text.replace(&token, &format_number(value, format));
            }
        }
        Some(text)
    }

    fn append_notes(&mut self) -> Result<(), String> {
        if self.notes.is_empty() {
            return Ok(());
        }
        self.in_note = true;
        let notes = std::mem::take(&mut self.notes);
        self.doc.push(Block::new(BlockKind::Rule));
        let mut sources = Vec::new();
        for file in ["footnotes", "endnotes"] {
            sources.push(self.package.xml(&join(&self.dir, &format!("{file}.xml")))?);
            // 註腳裡的連結與圖片有自己的關聯表；id 可能和內文重複，只補內文沒有的
            let path = join(&self.dir, &format!("_rels/{file}.xml.rels"));
            for (id, target) in read_rels(self.package, &path)? {
                self.rels.entry(id).or_insert(target);
            }
        }
        for (endnote, source) in [(false, &sources[0]), (true, &sources[1])] {
            let Some(xml) = source else { continue };
            let tree = parse_xml(xml)?;
            let bodies: HashMap<&str, Node> = elements(tree.root_element())
                .filter_map(|n| Some((attr(n, "id")?, n)))
                .collect();
            for (i, (is_end, id)) in notes.iter().enumerate() {
                let Some(node) = (*is_end == endnote)
                    .then(|| bodies.get(id.as_str()))
                    .flatten()
                else {
                    continue;
                };
                let mut blocks = self.nested(*node, 0);
                if let Some(first) = blocks.first_mut() {
                    first.marker = format!("[{}]", i + 1);
                }
                let at = self.doc.blocks.len();
                self.doc.anchors.insert(format!("note:{}", i + 1), at);
                for mut block in blocks {
                    block.indent = 1;
                    self.doc.push(block);
                }
            }
        }
        Ok(())
    }
}

/// 清單編號的寫法（DOCX 與 ODT 共用）
pub fn format_number(n: u32, format: &str) -> String {
    let letters = |base: u8| {
        // a…z、aa…zz：Word 是重複同一個字母
        let index = (n.max(1) - 1) % 26;
        let repeat = ((n.max(1) - 1) / 26 + 1).min(8) as usize;
        String::from((base + index as u8) as char).repeat(repeat)
    };
    match format {
        "lowerLetter" | "a" => letters(b'a'),
        "upperLetter" | "A" => letters(b'A'),
        "lowerRoman" | "i" => roman(n).to_lowercase(),
        "upperRoman" | "I" => roman(n),
        "decimalZero" => format!("{n:02}"),
        "decimalFullWidth" | "decimalFullWidth2" => n
            .to_string()
            .chars()
            .filter_map(|c| char::from_u32(c as u32 + 0xFEE0))
            .collect(),
        "decimalEnclosedCircle" | "decimalEnclosedCircleChinese" if (1..=20).contains(&n) => {
            char::from_u32(0x2460 + n - 1)
                .map(String::from)
                .unwrap_or_default()
        }
        "taiwaneseCounting"
        | "taiwaneseCountingThousand"
        | "chineseCounting"
        | "chineseCountingThousand"
        | "japaneseCounting"
        | "ideographDigital"
        | "一, 二, 三, ..." => chinese_number(n),
        "ideographTraditional" | "甲, 乙, 丙, ..." if (1..=10).contains(&n) => {
            pick("甲乙丙丁戊己庚辛壬癸", n)
        }
        "ideographZodiac" | "子, 丑, 寅, ..." if (1..=12).contains(&n) => {
            pick("子丑寅卯辰巳午未申酉戌亥", n)
        }
        _ => n.to_string(),
    }
}

fn pick(set: &str, n: u32) -> String {
    set.chars()
        .nth(n as usize - 1)
        .map(String::from)
        .unwrap_or_default()
}

fn roman(n: u32) -> String {
    if !(1..4000).contains(&n) {
        return n.to_string();
    }
    let mut n = n;
    let mut out = String::new();
    for (value, text) in [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        while n >= value {
            out.push_str(text);
            n -= value;
        }
    }
    out
}

fn chinese_number(n: u32) -> String {
    if !(1..10_000).contains(&n) {
        return n.to_string();
    }
    let digits: Vec<char> = "零一二三四五六七八九".chars().collect();
    let mut out = String::new();
    let mut pending_zero = false;
    for (value, unit) in [(1000, "千"), (100, "百"), (10, "十"), (1, "")] {
        let digit = (n / value % 10) as usize;
        if digit == 0 {
            pending_zero = !out.is_empty();
            continue;
        }
        if pending_zero {
            out.push('零');
            pending_zero = false;
        }
        // 十一，不是一十一
        if !(value == 10 && digit == 1 && out.is_empty()) {
            out.push(digits[digit]);
        }
        out.push_str(unit);
    }
    out
}
