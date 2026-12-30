//! Markdown（CommonMark + GitHub 常用擴充）→ 區塊

use std::path::Path;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use super::{
    local_image_path, push_clean, Align, Block, BlockKind, Cell, Document, Rich, Style, TableRow,
};

const MAX_LOCAL_IMAGE_BYTES: u64 = 64 << 20;

#[derive(Default)]
struct Table {
    aligns: Vec<Align>,
    rows: Vec<TableRow>,
    cells: Vec<Cell>,
}

struct Builder<'p> {
    doc: Document,
    base: &'p Path,
    rich: Rich,
    /// 目前段落的標題層級（0 = 內文）
    heading: u8,
    marker: String,
    /// 每一層清單的下一個編號（`None` = 項目符號）
    lists: Vec<Option<u64>>,
    quote: u8,
    align: Align,
    bold: u32,
    italic: u32,
    strike: u32,
    underline: u32,
    links: Vec<u32>,
    table: Option<Table>,
    /// 圖片的替代文字收集中：(目標, 文字)
    image: Option<(String, String)>,
    /// 段落裡的圖片：等這一段的文字送出後再放
    images: Vec<usize>,
    slugs: std::collections::HashMap<String, usize>,
}

pub fn parse(text: &str, base: &Path) -> Document {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let mut b = Builder {
        doc: Document::default(),
        base,
        rich: Rich::default(),
        heading: 0,
        marker: String::new(),
        lists: Vec::new(),
        quote: 0,
        align: Align::Left,
        bold: 0,
        italic: 0,
        strike: 0,
        underline: 0,
        links: Vec::new(),
        table: None,
        image: None,
        images: Vec::new(),
        slugs: Default::default(),
    };
    let mut code: Option<String> = None;
    let mut html: Option<String> = None;
    for event in Parser::new_ext(text, options) {
        if b.doc.overflow {
            break;
        }
        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                b.flush();
                let _ = matches!(kind, CodeBlockKind::Fenced(_));
                code = Some(String::new());
            }
            Event::Start(Tag::MetadataBlock(_)) => code = Some(String::new()),
            Event::End(TagEnd::CodeBlock | TagEnd::MetadataBlock(_)) => {
                if let Some(text) = code.take() {
                    let mut clean = String::new();
                    push_clean(&mut clean, text.strip_suffix('\n').unwrap_or(&text));
                    b.push_block(BlockKind::Code(clean));
                }
            }
            Event::Text(text) if code.is_some() => {
                if let Some(code) = &mut code {
                    code.push_str(&text);
                }
            }
            Event::Start(Tag::HtmlBlock) => {
                b.flush();
                html = Some(String::new());
            }
            Event::End(TagEnd::HtmlBlock) => {
                if let Some(text) = html.take() {
                    b.html(&text, true);
                    b.flush();
                }
            }
            Event::Html(text) | Event::Text(text) if html.is_some() => {
                if let Some(html) = &mut html {
                    html.push_str(&text);
                }
            }
            Event::Html(text) | Event::InlineHtml(text) => b.html(&text, false),
            Event::Start(tag) => b.start(tag),
            Event::End(tag) => b.end(tag),
            Event::Text(text) => b.text(&text),
            Event::Code(text) | Event::InlineMath(text) | Event::DisplayMath(text) => {
                let mut style = b.style();
                style.code = true;
                b.rich.push(&text, style);
            }
            Event::SoftBreak => b.soft_break(),
            Event::HardBreak => b.text("\n"),
            Event::Rule => {
                b.flush();
                b.push_block(BlockKind::Rule);
            }
            Event::FootnoteReference(name) => {
                let mut style = b.style();
                style.link = Some(b.doc.link(&format!("#fn:{name}")));
                b.rich.push(&format!("[{name}]"), style);
            }
            Event::TaskListMarker(done) => b.marker = if done { "☑" } else { "☐" }.to_string(),
        }
    }
    b.flush();
    b.doc
}

impl Builder<'_> {
    fn style(&self) -> Style {
        Style {
            bold: self.bold > 0,
            italic: self.italic > 0,
            strike: self.strike > 0,
            underline: self.underline > 0,
            code: false,
            link: self.links.last().copied(),
        }
    }

    fn text(&mut self, text: &str) {
        if let Some((_, alt)) = &mut self.image {
            alt.push_str(text);
            return;
        }
        let style = self.style();
        self.rich.push(text, style);
    }

    /// 原始檔裡的換行在 Markdown 等於一個空白；中日文之間不需要空白
    fn soft_break(&mut self) {
        let wide = self
            .rich
            .text
            .chars()
            .last()
            .is_some_and(|c| c >= '\u{2e80}');
        self.text(if wide { "" } else { " " });
    }

    fn push_block(&mut self, kind: BlockKind) {
        let mut block = Block::new(kind);
        block.indent = self.lists.len().min(12) as u8;
        block.quote = self.quote;
        block.align = self.align;
        block.marker = std::mem::take(&mut self.marker);
        self.doc.push(block);
    }

    /// 送出目前累積的段落與圖片
    fn flush(&mut self) {
        if self.table.is_some() {
            return;
        }
        self.rich.trim_end();
        let rich = std::mem::take(&mut self.rich);
        if !rich.is_blank() {
            let heading = self.heading;
            self.push_block(BlockKind::Text { rich, heading });
        }
        for index in std::mem::take(&mut self.images) {
            self.push_block(BlockKind::Image(index));
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph => self.flush(),
            Tag::Heading { level, .. } => {
                self.flush();
                self.heading = heading_number(level);
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.quote = self.quote.saturating_add(1);
            }
            Tag::List(start) => {
                self.flush();
                self.lists.push(start);
            }
            Tag::Item => {
                self.flush();
                let depth = self.lists.len();
                self.marker = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        let marker = format!("{n}.");
                        *n = n.saturating_add(1);
                        marker
                    }
                    _ => bullet(depth).to_string(),
                };
            }
            Tag::FootnoteDefinition(name) => {
                self.flush();
                self.doc
                    .anchors
                    .insert(format!("fn:{name}"), self.doc.blocks.len());
                self.marker = format!("[{name}]");
                self.lists.push(None);
            }
            Tag::Table(aligns) => {
                self.flush();
                self.table = Some(Table {
                    aligns: aligns
                        .iter()
                        .map(|a| match a {
                            Alignment::Center => Align::Center,
                            Alignment::Right => Align::Right,
                            _ => Align::Left,
                        })
                        .collect(),
                    ..Default::default()
                });
            }
            Tag::Emphasis => self.italic += 1,
            Tag::Strong => self.bold += 1,
            Tag::Strikethrough => self.strike += 1,
            Tag::Link { dest_url, .. } => {
                let link = self.doc.link(&dest_url);
                self.links.push(link);
            }
            Tag::Image { dest_url, .. } => {
                self.image = Some((dest_url.to_string(), String::new()));
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.flush(),
            TagEnd::Heading(_) => {
                self.rich.trim_end();
                let slug = self.unique_slug();
                self.doc.anchors.insert(slug, self.doc.blocks.len());
                self.flush();
                self.heading = 0;
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quote = self.quote.saturating_sub(1);
            }
            TagEnd::List(_) | TagEnd::FootnoteDefinition => {
                self.flush();
                self.lists.pop();
            }
            TagEnd::Item => {
                self.flush();
                if !self.marker.is_empty() {
                    // 沒有內容的項目也要顯示它的符號或編號
                    self.push_block(BlockKind::Text {
                        rich: Rich::default(),
                        heading: 0,
                    });
                }
            }
            TagEnd::TableCell => {
                let mut rich = std::mem::take(&mut self.rich);
                rich.trim_end();
                if let Some(table) = &mut self.table {
                    let align = table
                        .aligns
                        .get(table.cells.len())
                        .copied()
                        .unwrap_or_default();
                    table.cells.push(Cell {
                        rich,
                        span: 1,
                        align,
                    });
                }
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                if let Some(table) = &mut self.table {
                    table.rows.push(TableRow {
                        cells: std::mem::take(&mut table.cells),
                        header: tag == TagEnd::TableHead,
                        images: Vec::new(),
                    });
                }
            }
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    let mut base = Block::new(BlockKind::Rule);
                    base.indent = self.lists.len().min(12) as u8;
                    base.quote = self.quote;
                    self.doc.push_table(table.rows, Vec::new(), &base);
                    self.flush();
                }
            }
            TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
            TagEnd::Link => {
                self.links.pop();
            }
            TagEnd::Image => {
                if let Some((target, alt)) = self.image.take() {
                    self.add_image(&target, &alt, None);
                }
            }
            _ => {}
        }
    }

    fn add_image(&mut self, target: &str, alt: &str, width: Option<f32>) {
        let Some(path) = local_image_path(self.base, target) else {
            // 網路圖片不下載（開文件不應該自動連線），改成可以點的連結
            let label = if alt.trim().is_empty() { target } else { alt };
            let mut style = self.style();
            if style.link.is_none() {
                style.link = Some(self.doc.link(target));
            }
            self.rich.push(&format!("[{}]", label.trim()), style);
            return;
        };
        let key = format!("{}|{width:?}", path.to_string_lossy());
        let index = self.doc.add_image(&key, width, alt, || {
            crate::read_file_limited_to(&path, MAX_LOCAL_IMAGE_BYTES).ok()
        });
        self.images.push(index);
    }

    /// 和 GitHub 相同的標題錨點：小寫、去標點、空白換成連字號，重複的加編號
    fn unique_slug(&mut self) -> String {
        let slug: String = self
            .rich
            .text
            .trim()
            .to_lowercase()
            .chars()
            .filter_map(|c| match c {
                ' ' => Some('-'),
                c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
                _ => None,
            })
            .collect();
        let count = self.slugs.entry(slug.clone()).or_insert(0);
        *count += 1;
        if *count > 1 {
            format!("{slug}-{}", *count - 1)
        } else {
            slug
        }
    }

    /// 內嵌 HTML：只認得常見的排版標籤，其餘標籤略過、保留文字
    fn html(&mut self, html: &str, block: bool) {
        let mut rest = html;
        while !rest.is_empty() {
            let Some(open) = rest.find('<') else {
                self.html_text(rest, block);
                return;
            };
            self.html_text(&rest[..open], block);
            rest = &rest[open..];
            if let Some(comment) = rest.strip_prefix("<!--") {
                rest = comment.find("-->").map_or("", |i| &comment[i + 3..]);
                continue;
            }
            let Some(close) = rest.find('>') else {
                self.html_text(rest, block);
                return;
            };
            let tag = &rest[1..close];
            rest = &rest[close + 1..];
            let name: String = tag
                .trim_start_matches('/')
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect::<String>()
                .to_ascii_lowercase();
            let closing = tag.starts_with('/');
            if !closing && matches!(name.as_str(), "script" | "style") {
                let end = format!("</{name}");
                let lower = rest.to_ascii_lowercase();
                rest = lower.find(&end).map_or("", |i| &rest[i..]);
                continue;
            }
            self.html_tag(&name, tag, closing);
        }
    }

    fn html_text(&mut self, text: &str, block: bool) {
        let text = unescape(text);
        if !block {
            self.text(&text);
            return;
        }
        // HTML 區塊：連續空白等於一個空白
        for (i, word) in text.split_whitespace().enumerate() {
            let gap = !self.rich.text.is_empty() && !self.rich.text.ends_with(['\n', ' ']);
            if gap && (i > 0 || text.starts_with(char::is_whitespace)) {
                self.text(" ");
            }
            self.text(word);
        }
        if text.ends_with(char::is_whitespace) && !self.rich.text.is_empty() {
            self.text(" ");
        }
    }

    fn html_tag(&mut self, name: &str, tag: &str, closing: bool) {
        let bump = |n: &mut u32| {
            *n = if closing {
                n.saturating_sub(1)
            } else {
                n.saturating_add(1)
            }
        };
        match name {
            "br" => self.text("\n"),
            "hr" => {
                self.flush();
                self.push_block(BlockKind::Rule);
            }
            "b" | "strong" => bump(&mut self.bold),
            "i" | "em" => bump(&mut self.italic),
            "u" | "ins" => bump(&mut self.underline),
            "s" | "del" | "strike" => bump(&mut self.strike),
            "a" => {
                if closing {
                    self.links.pop();
                } else if let Some(href) = html_attr(tag, "href") {
                    let link = self.doc.link(&href);
                    self.links.push(link);
                }
            }
            "img" if self.table.is_none() || !closing => {
                if let Some(src) = html_attr(tag, "src") {
                    let alt = html_attr(tag, "alt").unwrap_or_default();
                    let width =
                        html_attr(tag, "width").and_then(|w| w.trim_end_matches("px").parse().ok());
                    self.add_image(&src, &alt, width);
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                self.heading = if closing {
                    0
                } else {
                    name.as_bytes()[1] - b'0'
                };
                self.set_html_align(tag, closing);
            }
            "p" | "div" | "center" | "details" | "summary" | "tr" | "table" | "section" => {
                self.flush();
                self.set_html_align(tag, closing);
                if name == "center" && !closing {
                    self.align = Align::Center;
                }
            }
            "li" => {
                self.flush();
                if !closing {
                    self.marker = bullet(1).to_string();
                }
            }
            "td" | "th" if closing => self.text("  "),
            _ => {}
        }
    }

    fn set_html_align(&mut self, tag: &str, closing: bool) {
        if closing {
            self.align = Align::Left;
        } else if let Some(value) = html_attr(tag, "align") {
            self.align = match value.to_ascii_lowercase().as_str() {
                "center" => Align::Center,
                "right" => Align::Right,
                _ => Align::Left,
            };
        }
    }
}

pub fn bullet(depth: usize) -> &'static str {
    match depth {
        0 | 1 => "•",
        2 => "◦",
        _ => "▪",
    }
}

fn heading_number(level: HeadingLevel) -> u8 {
    level as u8
}

/// 取出標籤裡的屬性值（有沒有引號都可以）
fn html_attr(tag: &str, key: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(found) = lower[from..].find(key) {
        let start = from + found;
        from = start + key.len();
        let boundary = tag[..start].ends_with(|c: char| c.is_whitespace() || c == '"' || c == '\'');
        let after = tag[from..].trim_start();
        if !boundary || !after.starts_with('=') {
            continue;
        }
        let value = after[1..].trim_start();
        let value = match value.chars().next() {
            Some(q @ ('"' | '\'')) => value[1..].split(q).next(),
            _ => value.split(|c: char| c.is_whitespace() || c == '/').next(),
        };
        return value.map(unescape);
    }
    None
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let entity = rest
            .char_indices()
            .take(12)
            .find(|(_, c)| *c == ';')
            .map(|(end, _)| (&rest[1..end], end + 1));
        let decoded = entity.and_then(|(name, len)| {
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => '\u{a0}',
                "copy" => '©',
                "mdash" => '—',
                "ndash" => '–',
                "hellip" => '…',
                _ => {
                    let number = name.strip_prefix('#')?;
                    let value = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => number.parse().ok()?,
                    };
                    char::from_u32(value)?
                }
            };
            Some((c, len))
        });
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}
