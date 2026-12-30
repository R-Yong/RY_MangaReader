use super::*;
use std::io::{Cursor, Write};

fn load_as(name: &str, bytes: &[u8]) -> Result<Document, String> {
    load_with(name, bytes, None, 0)
}

fn load_with(name: &str, bytes: &[u8], forced: Option<&str>, hint: u8) -> Result<Document, String> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).unwrap();
    load(&path, forced, hint)
}

fn package(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in parts {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// 每塊一行：編號、標題層級與內容，方便比對
fn dump(doc: &Document) -> String {
    let mut out = String::new();
    for b in &doc.blocks {
        let marker = if b.marker.is_empty() {
            String::new()
        } else {
            format!("{}{} ", "  ".repeat(b.indent as usize), b.marker)
        };
        let body = match &b.kind {
            BlockKind::Text { rich, heading } => {
                format!("{}{}", "#".repeat(*heading as usize), rich.text)
            }
            BlockKind::Code(text) => format!("`{text}`"),
            BlockKind::Row { cells, .. } => cells
                .iter()
                .map(|c| c.rich.text.as_str())
                .collect::<Vec<_>>()
                .join("|"),
            BlockKind::Image(_) => "<image>".to_string(),
            BlockKind::Rule => "---".to_string(),
        };
        out.push_str(&format!("{marker}{body}\n"));
    }
    out
}

fn styles_of(doc: &Document, text: &str) -> Style {
    doc.blocks
        .iter()
        .find_map(|b| match &b.kind {
            BlockKind::Text { rich, .. } => rich.runs().find(|(t, _)| *t == text).map(|(_, s)| s),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no run {text:?}"))
}

const TRAD: &str =
    "這是一份測試文件，用來確認程式能不能正確判斷編碼。\r\n第二行：天地玄黃，宇宙洪荒。";
const SIMP: &str =
    "这是一份测试文件，用来确认程序能不能正确判断编码。\r\n第二行：天地玄黄，宇宙洪荒。";
const JAPANESE: &str =
    "これは文字コードの判定を確認するためのテスト文書です。\r\n二行目：カタカナと漢字。";
const KOREAN: &str = "이것은 문자 인코딩을 확인하기 위한 시험 문서입니다.\r\n둘째 줄입니다.";
const RUSSIAN: &str =
    "Это тестовый документ для проверки определения кодировки текста.\r\nВторая строка.";

#[test]
fn encodings_are_detected() {
    use encoding_rs::*;
    for hint in 0..3 {
        for (encoding, text) in [
            (BIG5, TRAD),
            (GBK, SIMP),
            (SHIFT_JIS, JAPANESE),
            (EUC_JP, JAPANESE),
            (ISO_2022_JP, JAPANESE),
            (EUC_KR, KOREAN),
            (WINDOWS_1251, RUSSIAN),
            (KOI8_R, RUSSIAN),
            (UTF_8, TRAD),
        ] {
            let (bytes, _, lossy) = encoding.encode(text);
            assert!(!lossy);
            let (decoded, name) = encoding::decode(&bytes, None, hint);
            assert_eq!(decoded, text, "{} as {name}, hint {hint}", encoding.name());
            // 長文走的是純統計偵測，也要一樣正確
            let long = format!("{text}\r\n").repeat(40);
            let (bytes, _, _) = encoding.encode(&long);
            let (decoded, name) = encoding::decode(&bytes, None, hint);
            assert_eq!(
                decoded,
                long,
                "long {} as {name}, hint {hint}",
                encoding.name()
            );
        }
        for text in [TRAD, SIMP, JAPANESE, KOREAN, RUSSIAN, "plain ascii\r\ntext"] {
            let le: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let be: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
            let le32: Vec<u8> = text
                .chars()
                .flat_map(|c| (c as u32).to_le_bytes())
                .collect();
            assert_eq!(encoding::decode(&le, None, hint).0, text);
            assert_eq!(encoding::decode(&be, None, hint).0, text);
            for (bom, body) in [
                (&b"\xFF\xFE"[..], &le),
                (b"\xFE\xFF", &be),
                (b"\xFF\xFE\0\0", &le32),
                (b"\xEF\xBB\xBF", &text.as_bytes().to_vec()),
            ] {
                let bytes = [bom, body].concat();
                assert_eq!(encoding::decode(&bytes, None, hint).0, text);
            }
        }
    }
}

/// 舊式編碼的短文，不論介面語言
#[test]
fn short_western_and_cyrillic_texts() {
    use encoding_rs::*;
    for hint in 0..3 {
        for (encoding, text) in [
            (WINDOWS_1252, "Déjà vu à la carte, très bien"),
            (WINDOWS_1252, "Grüße aus München"),
            (WINDOWS_1251, "Привет, как дела? Всё хорошо."),
        ] {
            let (bytes, _, _) = encoding.encode(text);
            let (decoded, name) = encoding::decode(&bytes, None, hint);
            assert_eq!(decoded, text, "{} as {name}, hint {hint}", encoding.name());
        }
    }
}

/// 真正的 UTF-8 短文不能被誤判成中文
#[test]
fn short_utf8_is_not_mistaken() {
    for hint in 0..3 {
        for text in [
            "é",
            "café",
            "naïve façade",
            "Привет мир",
            "Ελλάδα",
            "über München",
            "שלום",
        ] {
            assert_eq!(encoding::decode(text.as_bytes(), None, hint).0, text);
        }
    }
}

/// 很短的內容證據不足，至少在介面語言相符時要猜對
#[test]
fn short_texts_follow_the_interface_language() {
    use encoding_rs::*;
    for (hint, encoding, texts) in [
        (
            0,
            BIG5,
            &[
                "測試",
                "第一章 開始",
                "你好",
                "目錄",
                "說明文字",
                "繁體中文",
            ][..],
        ),
        (
            1,
            GBK,
            &[
                "测试",
                "第一章 开始",
                "你好",
                "目录",
                "说明文字",
                "简体中文",
            ],
        ),
        (
            2,
            SHIFT_JIS,
            &["テスト", "はじめに", "第一章 始まり", "説明です"],
        ),
    ] {
        for text in texts {
            let (bytes, _, _) = encoding.encode(text);
            let (decoded, name) = encoding::decode(&bytes, None, hint);
            assert_eq!(&decoded, text, "{} as {name}", encoding.name());
        }
    }
}

#[test]
fn damaged_utf8_and_forced_encoding() {
    let mut bytes = TRAD.as_bytes().to_vec();
    bytes.pop(); // 檔案在字的中間被截斷
    let (text, name) = encoding::decode(&bytes, None, 0);
    assert_eq!(name, "UTF-8");
    assert!(text.starts_with("這是一份測試文件"));

    let (big5, _, _) = encoding_rs::BIG5.encode(TRAD);
    let doc = load_with("a.txt", &big5, Some("shift_jis"), 0).unwrap();
    assert_eq!(doc.encoding, Some("Shift_JIS"));
    let doc = load_with("a.txt", &big5, Some("big5"), 2).unwrap();
    assert!(dump(&doc).contains("天地玄黃"));
    for (_, label) in ENCODING_CHOICES {
        assert!(encoding_rs::Encoding::for_label(label.as_bytes()).is_some());
    }
}

#[test]
fn plain_text_keeps_every_line() {
    let text: String = (0..95).map(|i| format!("行 {i}\r\n\r\n")).collect();
    let doc = load_as("a.txt", text.as_bytes()).unwrap();
    let joined = dump(&doc);
    assert_eq!(joined.trim_end(), text.replace("\r\n", "\n").trim_end());
    // 沒有換行的超長內容要切塊，而且一個字都不能少
    let long = "字".repeat(100_000);
    let doc = load_as("a.txt", long.as_bytes()).unwrap();
    assert!(doc.blocks.len() > 10);
    assert_eq!(doc.char_count, 100_000);
    assert_eq!(dump(&load_as("a.txt", b"").unwrap()), "\n");
}

#[test]
fn markdown_is_formatted() {
    let source = "# 標題 One\n\n內文 **粗體** *斜體* ~~刪除~~ `code` [連結](https://example.com)\n換行\n\n\
        - 甲\n  1. 乙\n  2. 丙\n- [x] 完成\n\n> 引言\n\n```rust\nfn main() {}\n```\n\n\
        | a | b |\n|---|--:|\n| 1 | 2 |\n\n---\n<b>HTML</b> &amp; 文字\n\n![圖](https://example.com/a.png)\n\n註[^1]\n\n[^1]: 說明\n";
    let doc = load_as("a.md", source.as_bytes()).unwrap();
    assert_eq!(
        dump(&doc),
        "#標題 One\n內文 粗體 斜體 刪除 code 連結換行\n  • 甲\n    1. 乙\n    2. 丙\n  ☑ 完成\n引言\n\
         `fn main() {}`\na|b\n1|2\n---\nHTML & 文字\n[圖]\n註[1]\n  [1] 說明\n"
    );
    assert!(styles_of(&doc, "粗體").bold);
    assert!(styles_of(&doc, "斜體").italic);
    assert!(styles_of(&doc, "刪除").strike);
    assert!(styles_of(&doc, "code").code);
    assert!(styles_of(&doc, "HTML").bold);
    let link = styles_of(&doc, "連結").link.unwrap();
    assert_eq!(doc.links[link as usize], "https://example.com");
    assert_eq!(doc.anchors.get("標題-one"), Some(&0));
    assert!(doc.blocks.iter().any(|b| b.quote == 1));
    // 項目之間有空行的清單、空項目
    let doc = load_as("a.md", "- 甲\n\n- 乙\n-\n".as_bytes()).unwrap();
    assert_eq!(dump(&doc), "  • 甲\n  • 乙\n  • \n");
}

#[test]
fn markdown_reads_only_relative_images() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("img")).unwrap();
    let picture = dir.path().join("img/a b.png");
    image::RgbaImage::new(3, 2).save(&picture).unwrap();
    assert!(local_image_path(dir.path(), "img/a%20b.png").is_some());
    assert!(local_image_path(dir.path(), "./img/a b.png?raw=true").is_some());
    for target in [
        r"\\host\share\a.png",
        "//host/share/a.png",
        "/etc/a.png",
        "file:///C:/a.png",
        "https://example.com/a.png",
        "%5C%5Chost%5Cshare%5Ca.png",
        "missing.png",
        "",
    ] {
        assert!(local_image_path(dir.path(), target).is_none(), "{target}");
    }
    let path = dir.path().join("a.md");
    std::fs::write(&path, "文字 ![說明](img/a%20b.png)").unwrap();
    let doc = load(&path, None, 0).unwrap();
    assert_eq!(dump(&doc), "文字\n<image>\n");
    assert_eq!(doc.images[0].pixels.as_ref().unwrap().size, [3, 2]);
}

const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;

fn docx(body: &str, extra: &[(&str, &str)]) -> Vec<u8> {
    let document = format!("<w:document {W}><w:body>{body}</w:body></w:document>");
    let mut parts = vec![("word/document.xml", document.as_str())];
    parts.extend_from_slice(extra);
    package(&parts)
}

#[test]
fn docx_structure_is_kept() {
    let styles = format!(
        r#"<w:styles {W}><w:style w:styleId="1"><w:name w:val="heading 1"/></w:style>
        <w:style w:styleId="My"><w:name w:val="My"/><w:basedOn w:val="1"/><w:rPr><w:i/></w:rPr></w:style></w:styles>"#
    );
    let numbering = format!(
        r#"<w:numbering {W}><w:abstractNum w:abstractNumId="0">
        <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="taiwaneseCountingThousand"/><w:lvlText w:val="%1、"/></w:lvl>
        <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="(%2)"/></w:lvl>
        </w:abstractNum><w:num w:numId="5"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
    );
    let rels = r#"<Relationships><Relationship Id="rId1" Type="t" Target="https://example.com" TargetMode="External"/></Relationships>"#;
    let notes = format!(
        r#"<w:footnotes {W}><w:footnote w:id="2"><w:p><w:r><w:footnoteRef/><w:t>註腳</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let item = |level: u8, text: &str| {
        format!(
            r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="5"/></w:numPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
        )
    };
    let body = format!(
        r#"<w:p><w:pPr><w:pStyle w:val="My"/></w:pPr><w:r><w:t>標題</w:t></w:r></w:p>
        <w:p><w:r><w:rPr><w:b/></w:rPr><w:t>粗</w:t></w:r><w:r><w:rPr><w:b w:val="0"/></w:rPr><w:t xml:space="preserve"> 細</w:t></w:r>
        <w:r><w:rPr><w:vanish/></w:rPr><w:t>隱藏</w:t></w:r><w:del><w:r><w:delText>刪掉</w:delText></w:r></w:del>
        <w:hyperlink r:id="rId1"><w:r><w:t>連結</w:t></w:r></w:hyperlink><w:r><w:footnoteReference w:id="2"/></w:r></w:p>
        {}{}{}{}
        <w:tbl><w:tblGrid><w:gridCol w:w="2200"/><w:gridCol w:w="2200"/></w:tblGrid>
        <w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>合併</w:t></w:r></w:p></w:tc></w:tr>
        <w:tr><w:tc><w:p><w:r><w:t>左</w:t></w:r></w:p><w:p><w:r><w:t>二</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl>"#,
        item(0, "甲"),
        item(1, "乙"),
        item(0, "丙"),
        item(1, "丁"),
    );
    let bytes = docx(
        &body,
        &[
            ("word/styles.xml", &styles),
            ("word/numbering.xml", &numbering),
            ("word/_rels/document.xml.rels", rels),
            ("word/footnotes.xml", &notes),
        ],
    );
    let doc = load_as("a.docx", &bytes).unwrap();
    assert_eq!(
        dump(&doc),
        "#標題\n粗 細連結[1]\n  一、 甲\n    (1) 乙\n  二、 丙\n    (1) 丁\n合併\n左\n二|\n---\n  [1] 註腳\n"
    );
    assert!(styles_of(&doc, "標題").italic);
    assert!(styles_of(&doc, "粗").bold);
    assert!(!styles_of(&doc, " 細").bold);
    // 副檔名寫成 .doc 也要能開
    assert_eq!(load_as("a.doc", &bytes).unwrap().format, "DOCX");
}

#[test]
fn odt_structure_is_kept() {
    let ns = r#"xmlns:office="o" xmlns:text="t" xmlns:style="s" xmlns:table="b" xmlns:fo="f" xmlns:xlink="x""#;
    let content = format!(
        r#"<office:document-content {ns}><office:automatic-styles>
        <style:style style:name="T1"><style:text-properties fo:font-weight="bold"/></style:style>
        <text:list-style style:name="L1"><text:list-level-style-number text:level="1" style:num-format="1" style:num-suffix="."/>
        <text:list-level-style-bullet text:level="2"/></text:list-style></office:automatic-styles>
        <office:body><office:text><text:h text:outline-level="2">標題</text:h>
        <text:p>一<text:s text:c="3"/>二
           三 <text:span text:style-name="T1">粗</text:span><text:line-break/><text:a xlink:href="https://example.com">連結</text:a><text:note><text:note-citation>1</text:note-citation><text:note-body><text:p>註腳</text:p></text:note-body></text:note></text:p>
        <text:list text:style-name="L1"><text:list-item><text:p>甲</text:p><text:list><text:list-item><text:p>乙</text:p></text:list-item></text:list></text:list-item><text:list-item><text:p>丙</text:p></text:list-item></text:list>
        <table:table><table:table-column table:number-columns-repeated="2"/>
        <table:table-row><table:table-cell table:number-columns-spanned="2"><text:p>合併</text:p></table:table-cell><table:covered-table-cell/></table:table-row>
        <table:table-row><table:table-cell><text:p>左</text:p></table:table-cell><table:table-cell><text:p>右</text:p></table:table-cell></table:table-row></table:table>
        </office:text></office:body></office:document-content>"#
    );
    let doc = load_as("a.odt", &package(&[("content.xml", &content)])).unwrap();
    assert_eq!(
        dump(&doc),
        "##標題\n一   二 三 粗\n連結[1]\n  1. 甲\n    ◦ 乙\n  2. 丙\n合併\n左|右\n---\n  [1] 註腳\n"
    );
    assert!(styles_of(&doc, "粗").bold);
    let locked = package(&[
        ("META-INF/manifest.xml", "<m><encryption-data/></m>"),
        ("content.xml", "garbage"),
    ]);
    assert_eq!(load_as("a.odt", &locked).err().as_deref(), Some(ENCRYPTED));
}

/// 最小的 Word 97 檔案：一段 UTF-16、一段 Windows-1252
fn doc97(flags: u16) -> Vec<u8> {
    let wide = "中文\u{13} HYPERLINK \"x\" \u{14}連結\u{15}\r甲\u{7}乙\u{7}\u{7}";
    let narrow = b"caf\xE9\r";
    let units: Vec<u16> = wide.encode_utf16().collect();
    let total = units.len() + narrow.len();
    let mut word = vec![0u8; 0x400];
    word[0..2].copy_from_slice(&0xA5ECu16.to_le_bytes());
    word[2..4].copy_from_slice(&0xC1u16.to_le_bytes());
    word[10..12].copy_from_slice(&(0x0200 | flags).to_le_bytes());
    word[0x4C..0x50].copy_from_slice(&(total as u32).to_le_bytes());
    let wide_at = word.len() as u32;
    word.extend(units.iter().flat_map(|u| u.to_le_bytes()));
    let narrow_at = word.len() as u32;
    word.extend_from_slice(narrow);
    let mut plc = Vec::new();
    for cp in [0, units.len() as u32, total as u32] {
        plc.extend(cp.to_le_bytes());
    }
    for fc in [wide_at, (narrow_at * 2) | 0x4000_0000] {
        plc.extend([0, 0]);
        plc.extend(fc.to_le_bytes());
        plc.extend([0, 0]);
    }
    let mut table = vec![1, 2, 0, 9, 9, 2];
    table.extend((plc.len() as u32).to_le_bytes());
    table.extend(plc);
    word[0x1A6..0x1AA].copy_from_slice(&(table.len() as u32).to_le_bytes());
    let mut file = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    for (name, data) in [("/WordDocument", &word), ("/1Table", &table)] {
        file.create_stream(name).unwrap().write_all(data).unwrap();
    }
    file.flush().unwrap();
    file.into_inner().into_inner()
}

#[test]
fn doc97_text_is_extracted() {
    let doc = load_as("a.doc", &doc97(0)).unwrap();
    assert_eq!(dump(&doc), "中文連結\n甲\t乙\ncafé\n");
    assert_eq!(
        load_as("a.doc", &doc97(0x0100)).err().as_deref(),
        Some(ENCRYPTED)
    );
    assert_eq!(load_as("a.doc", b"{\\rtf1 x}").err().as_deref(), Some(RTF));
}

#[test]
fn deeply_nested_xml_does_not_overflow() {
    // 巢狀極深的 XML：和正式環境一樣在加大堆疊的執行緒裡跑
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(|| {
            for tag in ["w:sdtContent", "w:ins", "w:tbl", "w:r", "w:x"] {
                let n = 50_000;
                let body = format!(
                    "<w:p>{}<w:t>x</w:t>{}</w:p>",
                    format!("<{tag}>").repeat(n),
                    format!("</{tag}>").repeat(n)
                );
                let _ = load_as("a.docx", &docx(&body, &[]));
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn damaged_documents_never_panic() {
    // 外部實體
    let evil = r#"<!DOCTYPE x [<!ENTITY a SYSTEM "file:///c:/windows/win.ini">]><x>&a;</x>"#;
    assert!(load_as("a.docx", &package(&[("word/document.xml", evil)])).is_err());
    assert!(load_as("a.docx", b"not a zip").is_err());
    assert!(load_as("a.docx", &package(&[("x", "y")])).is_err());

    // 隨機破壞：不可以 panic
    let samples = [
        ("a.docx", docx("<w:p><w:r><w:t>文字</w:t></w:r></w:p>", &[])),
        ("a.doc", doc97(0)),
        (
            "a.md",
            "# 標題\n\n| a |\n|--|\n| <img src=x> |\n"
                .as_bytes()
                .to_vec(),
        ),
        ("a.txt", encoding_rs::BIG5.encode(TRAD).0.into_owned()),
    ];
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    for (name, valid) in samples {
        for _ in 0..200 {
            let mut bytes = valid.clone();
            for _ in 0..next(6) + 1 {
                let at = next(bytes.len());
                bytes[at] = next(256) as u8;
            }
            if next(4) == 0 {
                bytes.truncate(next(bytes.len()).max(1));
            }
            let _ = load_as(name, &bytes);
        }
    }
}
