//! 文字編碼判斷與解碼
//!
//! 順序：BOM → 沒有 BOM 的 UTF-16 → ISO-2022-JP → UTF-8 → 舊式編碼統計偵測。
//! 內容很短時任何偵測都可能猜錯，所以畫面上另外提供手動指定。

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::Encoding;

/// 手動指定編碼的選項：(顯示名稱, encoding_rs 的標籤)
pub const ENCODING_CHOICES: &[(&str, &str)] = &[
    ("UTF-8", "utf-8"),
    ("UTF-16 LE", "utf-16le"),
    ("UTF-16 BE", "utf-16be"),
    ("Big5", "big5"),
    ("GB18030 / GBK", "gb18030"),
    ("Shift_JIS", "shift_jis"),
    ("EUC-JP", "euc-jp"),
    ("ISO-2022-JP", "iso-2022-jp"),
    ("EUC-KR", "euc-kr"),
    ("Windows-1250", "windows-1250"),
    ("Windows-1251", "windows-1251"),
    ("Windows-1252", "windows-1252"),
    ("Windows-1253", "windows-1253"),
    ("Windows-1254", "windows-1254"),
    ("Windows-1255", "windows-1255"),
    ("Windows-1256", "windows-1256"),
    ("Windows-1258", "windows-1258"),
    ("Windows-874", "windows-874"),
    ("KOI8-R", "koi8-r"),
];

/// 偵測只看開頭這麼多位元組，大檔案才不會變慢
const SAMPLE_BYTES: usize = 4 << 20;

/// 回傳 (文字, 使用的編碼名稱)。
/// `language_hint`：0＝繁體優先、1＝簡體優先、2＝日文優先，只在統計結果接近時有影響。
pub fn decode(bytes: &[u8], forced: Option<&str>, language_hint: u8) -> (String, &'static str) {
    if let Some(encoding) = forced.and_then(|label| Encoding::for_label(label.as_bytes())) {
        let (text, _) = encoding.decode_with_bom_removal(bytes);
        return (text.into_owned(), encoding.name());
    }
    if let Some(result) = decode_bom(bytes) {
        return result;
    }
    let sample = &bytes[..bytes.len().min(SAMPLE_BYTES)];
    if let Some(encoding) = detect_utf16(sample) {
        let (text, _) = encoding.decode_without_bom_handling(bytes);
        return (text.into_owned(), encoding.name());
    }
    // ISO-2022-JP 全是 7 位元，也是合法的 UTF-8，要先看跳脫序列
    if bytes.windows(3).any(|w| {
        matches!(
            w,
            [0x1B, b'$', b'@' | b'B'] | [0x1B, b'(', b'J' | b'I' | b'B']
        )
    }) {
        let encoding = encoding_rs::ISO_2022_JP;
        if let Some(text) = encoding.decode_without_bom_handling_and_without_replacement(bytes) {
            return (text.into_owned(), encoding.name());
        }
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        if let Some((text, encoding)) = accidental_utf8(text, language_hint) {
            return (text, encoding.name());
        }
        return (text.to_string(), "UTF-8");
    }
    let encoding = if mostly_utf8(sample) {
        encoding_rs::UTF_8
    } else {
        detect_legacy(sample, language_hint)
    };
    let (text, _) = encoding.decode_without_bom_handling(bytes);
    (text.into_owned(), encoding.name())
}

/// 文件內的 XML：規格只允許 UTF-8 與 UTF-16
pub fn decode_xml(bytes: &[u8]) -> String {
    if let Some((text, _)) = decode_bom(bytes) {
        return text;
    }
    let encoding = match bytes {
        [b'<', 0, ..] => encoding_rs::UTF_16LE,
        [0, b'<', ..] => encoding_rs::UTF_16BE,
        _ => encoding_rs::UTF_8,
    };
    encoding.decode_without_bom_handling(bytes).0.into_owned()
}

fn decode_bom(bytes: &[u8]) -> Option<(String, &'static str)> {
    // UTF-32 LE 的 BOM 開頭和 UTF-16 LE 相同，要先判斷
    let utf32 = |rest: &[u8], read: fn([u8; 4]) -> u32| {
        rest.as_chunks::<4>()
            .0
            .iter()
            .map(|c| char::from_u32(read(*c)).unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect::<String>()
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE, 0, 0]) {
        return Some((utf32(rest, u32::from_le_bytes), "UTF-32LE"));
    }
    if let Some(rest) = bytes.strip_prefix(&[0, 0, 0xFE, 0xFF]) {
        return Some((utf32(rest, u32::from_be_bytes), "UTF-32BE"));
    }
    let (encoding, len) = Encoding::for_bom(bytes)?;
    let (text, _) = encoding.decode_without_bom_handling(&bytes[len..]);
    Some((text.into_owned(), encoding.name()))
}

fn is_common_char(c: char) -> bool {
    c.is_ascii_graphic()
        || matches!(c, ' ' | '\n' | '\r' | '\t' | '\u{3000}'..='\u{30ff}' | '\u{ff01}'..='\u{ff5e}')
        || crate::COMMON_HANZI_TRAD.contains(c)
        || crate::COMMON_HANZI_SIMP.contains(c)
}

/// 沒有 BOM 的 UTF-16：兩種位元組順序都解解看，看哪一種「常見字」夠多。
/// 沒有 NUL（內容沒有半形字與換行）時證據較弱，要求更高。
fn detect_utf16(sample: &[u8]) -> Option<&'static Encoding> {
    if sample.len() < 2 {
        return None;
    }
    let sample = &sample[..sample.len().min(64 << 10) & !1];
    let has_nul = sample.contains(&0);
    if !has_nul && std::str::from_utf8(sample).is_ok() {
        return None;
    }
    let score = |read: fn([u8; 2]) -> u16| {
        let units = sample.as_chunks::<2>().0.iter().map(|c| read(*c));
        let (mut total, mut common, mut bad) = (0usize, 0usize, 0usize);
        for c in char::decode_utf16(units) {
            total += 1;
            match c {
                Ok(c) if is_common_char(c) => common += 1,
                Ok('\0') | Ok('\u{e000}'..='\u{f8ff}') | Err(_) => bad += 1,
                Ok(_) => {}
            }
        }
        let total = total.max(1) as f32;
        (common as f32 / total, bad as f32 / total)
    };
    let le = score(u16::from_le_bytes);
    let be = score(u16::from_be_bytes);
    let ((common, bad), encoding) = if le.0 >= be.0 {
        (le, encoding_rs::UTF_16LE)
    } else {
        (be, encoding_rs::UTF_16BE)
    };
    // 俄文、韓文等的 UTF-16 常見字只有空白與換行，但壞字元也幾乎沒有
    let needed = if has_nul { 0.08 } else { 0.5 };
    (common >= needed && bad < 0.02).then_some(encoding)
}

/// 只有幾個中文字的舊式編碼檔案，位元組可能剛好也是合法的 UTF-8
/// （著名的例子是記事本的「联通」）。條件訂得很嚴：非 ASCII 全是兩位元組序列、數量很少，
/// 而且用舊式編碼解出來「每個字」都是常用漢字，才推翻 UTF-8。
fn accidental_utf8(text: &str, language_hint: u8) -> Option<(String, &'static Encoding)> {
    let mut count = 0;
    for c in text.chars().filter(|c| !c.is_ascii()) {
        count += 1;
        if count > 16 || c > '\u{7ff}' {
            return None;
        }
    }
    if count < 2 {
        return None;
    }
    let order = if language_hint == 1 {
        [encoding_rs::GB18030, encoding_rs::BIG5]
    } else {
        [encoding_rs::BIG5, encoding_rs::GB18030]
    };
    order.into_iter().find_map(|encoding| {
        let decoded =
            encoding.decode_without_bom_handling_and_without_replacement(text.as_bytes())?;
        decoded
            .chars()
            .filter(|c| !c.is_ascii())
            .all(|c| crate::COMMON_HANZI_TRAD.contains(c) || crate::COMMON_HANZI_SIMP.contains(c))
            .then(|| (decoded.into_owned(), encoding))
    })
}

/// 大致是 UTF-8、只有少數位元組損壞（例如檔案被截斷）：仍當成 UTF-8
fn mostly_utf8(sample: &[u8]) -> bool {
    let (mut good, mut broken) = (0usize, 0usize);
    for chunk in sample.utf8_chunks() {
        good += chunk.valid().chars().filter(|c| !c.is_ascii()).count();
        broken += usize::from(!chunk.invalid().is_empty());
    }
    good >= 4 && broken * 20 <= good
}

fn detect_legacy(sample: &[u8], language_hint: u8) -> &'static Encoding {
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
    detector.feed(sample, true);
    // 不給地區提示：它的影響很大，提示「tw」時連明顯是 GBK 的長文都會猜成 Big5
    let guess = detector.guess(None, Utf8Detection::Deny);
    let guess = if guess == encoding_rs::GBK {
        // GB18030 是 GBK 的超集合，少用字也解得出來
        encoding_rs::GB18030
    } else {
        guess
    };
    review_cjk(sample, guess, language_hint)
}

/// 用「常用字比例」複查中日文編碼，只有明顯較好時才推翻統計偵測的結果。
/// 內容很短時統計偵測常猜錯，這時主要靠這裡與介面語言判斷。
fn review_cjk(sample: &[u8], guess: &'static Encoding, language_hint: u8) -> &'static Encoding {
    let sample = &sample[..sample.len().min(32 << 10)];
    let share = |encoding: &'static Encoding| -> f32 {
        let (text, _) = encoding.decode_without_bom_handling(sample);
        let japanese = encoding == encoding_rs::SHIFT_JIS || encoding == encoding_rs::EUC_JP;
        let (mut total, mut common, mut kana) = (0.0_f32, 0.0_f32, false);
        for c in text.chars().filter(|c| !c.is_ascii()) {
            total += 1.0;
            match c {
                // 解不開的位元組：強烈的反面證據
                char::REPLACEMENT_CHARACTER => common -= 3.0,
                // 半形片假名與私人造字區：幾乎都是猜錯編碼的產物
                '\u{ff61}'..='\u{ff9f}' | '\u{e000}'..='\u{f8ff}' => common -= 1.0,
                '\u{3041}'..='\u{30fa}' => {
                    // EUC-JP 用中文編碼也解得出一樣的假名，不能當成中文的證據
                    kana = true;
                    common += if japanese { 1.0 } else { 0.0 };
                }
                c if is_common_char(c) => common += 1.0,
                _ => {}
            }
        }
        // 沒有假名就沒有日文的證據；只有日文介面才接受全漢字的 Shift_JIS
        if japanese && !kana && !(language_hint == 2 && encoding == encoding_rs::SHIFT_JIS) {
            return 0.0;
        }
        common / total.max(1.0)
    };
    use encoding_rs::{BIG5, EUC_JP, GB18030, SHIFT_JIS};
    let order = match language_hint {
        1 => [GB18030, BIG5, SHIFT_JIS, EUC_JP],
        2 => [SHIFT_JIS, EUC_JP, BIG5, GB18030],
        _ => [BIG5, GB18030, SHIFT_JIS, EUC_JP],
    };
    let mut best = (-1.0, guess);
    for encoding in order {
        let value = share(encoding);
        if value > best.0 + 0.1 {
            best = (value, encoding);
        }
    }
    if best.0 >= 0.4 && best.0 > share(guess) + 0.1 {
        best.1
    } else if sample.iter().filter(|b| **b >= 0x80).count() <= 24 && share(guess) < 0.4 {
        // 只有幾個字，統計完全不可靠：找第一個「全部落在常用字區」的編碼，介面語言的優先
        order
            .into_iter()
            .find(|encoding| *encoding != EUC_JP && in_frequent_area(encoding, sample))
            .unwrap_or(guess)
    } else {
        guess
    }
}

/// 雙位元組編碼把常用字集中排在前面的區段；檢查每個字是不是都在那裡
fn in_frequent_area(encoding: &'static Encoding, sample: &[u8]) -> bool {
    let mut bytes = sample.iter().copied();
    while let Some(lead) = bytes.next() {
        if lead < 0x80 {
            continue;
        }
        let Some(trail) = bytes.next() else {
            return false;
        };
        let frequent = if encoding == encoding_rs::BIG5 {
            matches!(lead, 0xA1..=0xC6) && matches!(trail, 0x40..=0x7E | 0xA1..=0xFE)
        } else if encoding == encoding_rs::GB18030 {
            matches!(lead, 0xA1..=0xA3 | 0xB0..=0xD7) && matches!(trail, 0xA1..=0xFE)
        } else {
            matches!(lead, 0x81..=0x83 | 0x88..=0x98) && matches!(trail, 0x40..=0x7E | 0x80..=0xFC)
        };
        if !frequent {
            return false;
        }
    }
    true
}
