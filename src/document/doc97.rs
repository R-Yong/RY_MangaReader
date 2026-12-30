//! 舊版 Word 97～2003 的 .doc：只取出文字
//!
//! 格式說明見 Microsoft 公開的 [MS-DOC]。文字分散在多個「片段」（piece），
//! 每一段可能是 UTF-16 或 Windows-1252，要依片段表接起來，不能直接掃描檔案。

use std::io::{Cursor, Read};

use super::{Block, Document, Rich, DAMAGED, ENCRYPTED, MAX_TOTAL_TEXT, OLD_WORD, TOO_LARGE};

const MAX_STREAM_BYTES: u64 = 256 << 20;

type Compound = cfb::CompoundFile<Cursor<Vec<u8>>>;

fn stream(file: &mut Compound, name: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    file.open_stream(name)
        .map_err(|_| DAMAGED.to_string())?
        .take(MAX_STREAM_BYTES + 1)
        .read_to_end(&mut out)
        .map_err(|_| DAMAGED.to_string())?;
    if out.len() as u64 > MAX_STREAM_BYTES {
        return Err(TOO_LARGE.to_string());
    }
    Ok(out)
}

fn u16_at(data: &[u8], at: usize) -> Result<u16, String> {
    data.get(at..at.saturating_add(2))
        .and_then(|b| b.try_into().ok())
        .map(u16::from_le_bytes)
        .ok_or_else(|| DAMAGED.to_string())
}

fn u32_at(data: &[u8], at: usize) -> Result<usize, String> {
    data.get(at..at.saturating_add(4))
        .and_then(|b| b.try_into().ok())
        .map(|b| u32::from_le_bytes(b) as usize)
        .ok_or_else(|| DAMAGED.to_string())
}

pub fn parse(bytes: Vec<u8>) -> Result<Document, String> {
    let mut file = cfb::CompoundFile::open(Cursor::new(bytes)).map_err(|_| DAMAGED.to_string())?;
    // 有密碼的 .docx 外面包的也是 OLE 容器
    if file.exists("/EncryptedPackage") {
        return Err(ENCRYPTED.to_string());
    }
    let word = stream(&mut file, "/WordDocument")?;
    let (ident, version, flags) = (u16_at(&word, 0)?, u16_at(&word, 2)?, u16_at(&word, 10)?);
    if ident != 0xA5EC || version < 0xC1 {
        return Err(OLD_WORD.to_string());
    }
    if flags & 0x0100 != 0 {
        return Err(ENCRYPTED.to_string());
    }
    let table = stream(
        &mut file,
        if flags & 0x0200 != 0 {
            "/1Table"
        } else {
            "/0Table"
        },
    )?;
    let text = read_pieces(&word, &table)?;
    let mut doc = Document {
        format: "DOC",
        ..Default::default()
    };
    for paragraph in clean_markup(&text).split('\n') {
        doc.push(Block::text(Rich::plain(paragraph)));
    }
    Ok(doc)
}

fn read_pieces(word: &[u8], table: &[u8]) -> Result<String, String> {
    // 只取本文；後面接著的註腳、頁首、註解不顯示
    let main_len = u32_at(word, 0x4C)?;
    let clx_at = u32_at(word, 0x01A2)?;
    let clx_len = u32_at(word, 0x01A6)?;
    let clx = table
        .get(clx_at..clx_at.saturating_add(clx_len))
        .ok_or(DAMAGED)?;
    // 片段表前面可能有數個格式設定（類型 1），逐一跳過
    let mut at = 0;
    while clx.get(at) == Some(&1) {
        at += 3 + u16_at(clx, at + 1)? as usize;
    }
    if clx.get(at) != Some(&2) {
        return Err(DAMAGED.to_string());
    }
    let len = u32_at(clx, at + 1)?;
    let pieces = clx
        .get(at + 5..(at + 5).saturating_add(len))
        .ok_or(DAMAGED)?;
    let count = pieces.len().saturating_sub(4) / 12;
    let mut units: Vec<u16> = Vec::new();
    let mut out = String::new();
    for i in 0..count {
        let start = u32_at(pieces, i * 4)?;
        let end = u32_at(pieces, i * 4 + 4)?.min(main_len);
        if start >= end {
            continue;
        }
        let fc = u32_at(pieces, (count + 1) * 4 + i * 8 + 2)?;
        let chars = end - start;
        // 片段可以互相重疊，總量要另外限制
        if out.len() + chars > MAX_TOTAL_TEXT {
            return Err(TOO_LARGE.to_string());
        }
        let offset = fc & 0x3FFF_FFFF;
        if fc & 0x4000_0000 != 0 {
            let offset = offset / 2;
            let raw = word.get(offset..offset + chars).ok_or(DAMAGED)?;
            flush_units(&mut units, &mut out);
            out.push_str(&encoding_rs::WINDOWS_1252.decode_without_bom_handling(raw).0);
        } else {
            let raw = word.get(offset..offset + chars * 2).ok_or(DAMAGED)?;
            // 代理對可能剛好跨在兩個片段之間，所以先累積再一起轉換
            units.extend(
                raw.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| u16::from_le_bytes(*b)),
            );
        }
        if units.len() > 1 << 20 {
            let carry = units.pop_if(|u| (0xD800..0xDC00).contains(u));
            flush_units(&mut units, &mut out);
            units.extend(carry);
        }
    }
    flush_units(&mut units, &mut out);
    Ok(out)
}

fn flush_units(units: &mut Vec<u16>, out: &mut String) {
    out.push_str(&String::from_utf16_lossy(units));
    units.clear();
}

/// 處理 Word 內嵌在文字裡的特殊字元
fn clean_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    // 欄位：0x13 代碼 0x14 結果 0x15。只顯示結果。每一層記錄「是否還在代碼裡」。
    let mut fields: Vec<bool> = Vec::new();
    let mut open_codes = 0usize;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{13}' => {
                fields.push(true);
                open_codes += 1;
                continue;
            }
            '\u{14}' => {
                if let Some(code) = fields.last_mut() {
                    open_codes -= usize::from(std::mem::take(code));
                }
                continue;
            }
            '\u{15}' => {
                open_codes -= usize::from(fields.pop().unwrap_or(false));
                continue;
            }
            _ => {}
        }
        if open_codes > 0 {
            continue;
        }
        match c {
            '\r' | '\u{b}' | '\u{c}' | '\u{e}' => out.push('\n'),
            // 儲存格結尾；連續兩個表示一列結束
            '\u{7}' => {
                if chars.peek() == Some(&'\u{7}') {
                    chars.next();
                    out.push('\n');
                } else {
                    out.push('\t');
                }
            }
            '\u{1e}' => out.push('-'),
            c => super::push_clean(&mut out, c.encode_utf8(&mut [0; 4])),
        }
    }
    out.truncate(out.trim_end().len());
    out
}
