// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! 依檔頭特徵碼判斷圖片格式。副檔名寫錯的檔案也能正確解碼，
//! 「圖片資訊」視窗顯示的格式也以這裡的判斷為準。

use resvg::{tiny_skia, usvg};

/// 程式認得的圖片格式
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ImgFormat {
    Jpeg,
    Png,
    Gif,
    Bmp,
    Webp,
    Ico,
    Tiff,
    Psd,
    Avif,
    Jxl,
    Clip,
    Svg,
}

impl ImgFormat {
    /// 顯示用的格式名稱（各語言相同）
    pub fn label(self) -> &'static str {
        match self {
            ImgFormat::Jpeg => "JPEG",
            ImgFormat::Png => "PNG",
            ImgFormat::Gif => "GIF",
            ImgFormat::Bmp => "BMP",
            ImgFormat::Webp => "WebP",
            ImgFormat::Ico => "ICO",
            ImgFormat::Tiff => "TIFF",
            ImgFormat::Psd => "PSD",
            ImgFormat::Avif => "AVIF",
            ImgFormat::Jxl => "JPEG XL",
            ImgFormat::Clip => "CLIP",
            ImgFormat::Svg => "SVG",
        }
    }
}

/// 看檔案開頭判斷格式；認不出來回傳 `None`
pub fn sniff(b: &[u8]) -> Option<ImgFormat> {
    if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(ImgFormat::Jpeg);
    }
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(ImgFormat::Png);
    }
    if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        return Some(ImgFormat::Gif);
    }
    if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        return Some(ImgFormat::Webp);
    }
    if b.starts_with(b"BM") && b.len() >= 26 {
        return Some(ImgFormat::Bmp);
    }
    if b.starts_with(&[0, 0, 1, 0]) {
        return Some(ImgFormat::Ico);
    }
    if b.starts_with(b"II*\0") || b.starts_with(b"MM\0*") {
        return Some(ImgFormat::Tiff);
    }
    if b.starts_with(b"8BPS") {
        return Some(ImgFormat::Psd);
    }
    if b.starts_with(b"CSFCHUNK") {
        return Some(ImgFormat::Clip);
    }
    // JPEG XL：裸 codestream 或 ISOBMFF 容器
    if b.starts_with(&[0xFF, 0x0A])
        || b.starts_with(&[
            0, 0, 0, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
        ])
    {
        return Some(ImgFormat::Jxl);
    }
    if is_avif(b) {
        return Some(ImgFormat::Avif);
    }
    // 文字格式放最後：二進位格式的檔頭都不會以 `<` 或 gzip 標記開頭，不會誤判
    if is_svg(b) {
        return Some(ImgFormat::Svg);
    }
    None
}

/// ISOBMFF 的 ftyp 方塊裡，主要品牌或相容品牌有 avif / avis 就是 AVIF。
/// HEIC（heic / mif1 而沒有 avif）不算：HEVC 圖片有專利疑慮，不支援。
fn is_avif(b: &[u8]) -> bool {
    if b.get(4..8) != Some(b"ftyp") {
        return false;
    }
    let size = match b.get(0..4) {
        Some(s) => u32::from_be_bytes([s[0], s[1], s[2], s[3]]) as usize,
        None => return false,
    };
    // ftyp 方塊至少 16 位元組；過大的值不可信，只看實際有的範圍
    let end = size.clamp(16, 256).min(b.len());
    if end < 12 {
        return false;
    }
    // 主要品牌在 8..12，相容品牌從 16 開始每 4 位元組一個
    let is_av = |brand: &[u8]| brand == b"avif" || brand == b"avis";
    if is_av(&b[8..12]) {
        return true;
    }
    let mut at = 16;
    while at + 4 <= end {
        if is_av(&b[at..at + 4]) {
            return true;
        }
        at += 4;
    }
    false
}

/// 依序讀取位元組，每一步都檢查剩餘長度；檔案內容不可信，不能用索引直接取值
struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.pos.checked_add(n).filter(|&e| e <= self.data.len());
        let end = end.ok_or_else(|| PSD_DAMAGED.to_string())?;
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    fn u16(&mut self) -> Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u64(&mut self) -> Result<u64, String> {
        let b = self.take(8)?;
        Ok(u64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }
    fn skip(&mut self, n: u64) -> Result<(), String> {
        let n = usize::try_from(n).map_err(|_| PSD_DAMAGED.to_string())?;
        self.take(n).map(|_| ())
    }
}

const PSD_DAMAGED: &str = "PSD 檔案損毀";
const PSD_UNSUPPORTED: &str = "不支援的 PSD 色彩模式";

/// 解出 PSD / PSB 的合成圖（Photoshop 存檔時把所有可見圖層合成好的那一張）。
/// 不處理個別圖層：閱讀器只需要作品的樣子，自己合成圖層要重做混合模式與特效，既慢又容易出錯。
///
/// 支援 8／16 位元的 RGB、灰階、CMYK、索引色、雙色調，以及 1 位元的點陣圖模式；
/// 未壓縮與 RLE 兩種壓縮。額外的色版（Alpha 色版、選取範圍）一律忽略，結果是不透明的圖。
/// 先讀檔頭檢查尺寸與記憶體上限，通過才配置記憶體。
pub fn decode_psd(
    data: &[u8],
    max_side: u32,
    max_pixels: u64,
    max_alloc: u64,
) -> Result<image::RgbaImage, String> {
    let mut c = Cursor { data, pos: 0 };
    if c.take(4)? != b"8BPS" {
        return Err(PSD_DAMAGED.to_string());
    }
    let version = c.u16()?;
    let psb = match version {
        1 => false,
        2 => true,
        _ => return Err(PSD_DAMAGED.to_string()),
    };
    c.take(6)?;
    let channels = c.u16()? as usize;
    let height = c.u32()?;
    let width = c.u32()?;
    let depth = c.u16()?;
    let mode = c.u16()?;
    if channels == 0 || channels > 56 || width == 0 || height == 0 {
        return Err(PSD_DAMAGED.to_string());
    }
    if width > max_side || height > max_side || width as u64 * height as u64 > max_pixels {
        return Err(format!("圖片尺寸過大（{width}×{height}），已略過"));
    }
    // 各模式需要的色版數
    let needed = match (mode, depth) {
        (0, 1) => 1,              // 點陣圖
        (1 | 2 | 8, 8 | 16) => 1, // 灰階、索引色、雙色調（合成圖以灰階存放）
        (3, 8 | 16) => 3,         // RGB
        (4, 8 | 16) => 4,         // CMYK
        _ => return Err(PSD_UNSUPPORTED.to_string()),
    };
    if channels < needed {
        return Err(PSD_DAMAGED.to_string());
    }
    let color_data_len = c.u32()?;
    let color_data = c.take(color_data_len as usize)?;
    if mode == 2 && color_data.len() < 768 {
        return Err(PSD_DAMAGED.to_string());
    }
    let resources_len = c.u32()?;
    c.skip(resources_len as u64)?;
    let layers_len = if psb { c.u64()? } else { c.u32()? as u64 };
    c.skip(layers_len)?;

    let (w, h) = (width as usize, height as usize);
    let row_bytes = match depth {
        1 => w.div_ceil(8),
        8 => w,
        _ => w * 2,
    };
    // 輸出是唯一的大塊記憶體：各色版逐列解開後直接寫進輸出，不另外暫存整個色版
    let out_len = w * h * 4;
    if out_len as u64 > max_alloc {
        return Err(format!("圖片尺寸過大（{width}×{height}），已略過"));
    }
    let compression = c.u16()?;
    let counts = match compression {
        0 => None,
        1 => {
            // 每一列壓縮後的長度表（所有色版的每一列），PSB 是 4 位元組；只需要前 `needed` 個色版的部分
            let mut counts = Vec::with_capacity(h * needed);
            for i in 0..h * channels {
                let n = if psb {
                    c.u32()? as usize
                } else {
                    c.u16()? as usize
                };
                if i < h * needed {
                    counts.push(n);
                }
            }
            Some(counts)
        }
        _ => return Err(PSD_UNSUPPORTED.to_string()),
    };
    let mut out = vec![0u8; out_len];
    let mut row_buf = vec![0u8; row_bytes];
    // 色版資料依「色版 0 的每一列、色版 1 的每一列…」排列，額外的色版排在最後，不必讀
    for ch in 0..needed {
        for y in 0..h {
            let row: &[u8] = match &counts {
                None => c.take(row_bytes)?,
                Some(counts) => {
                    unpack_bits(c.take(counts[ch * h + y])?, &mut row_buf)?;
                    &row_buf
                }
            };
            let dst = &mut out[y * w * 4..(y + 1) * w * 4];
            for x in 0..w {
                // 每個色版取 8 位元的值（16 位元取高位元組）
                let v = match depth {
                    // 點陣圖模式：1 是黑
                    1 => {
                        if row[x / 8] >> (7 - (x % 8)) & 1 == 1 {
                            0
                        } else {
                            255
                        }
                    }
                    8 => row[x],
                    _ => row[x * 2],
                };
                // CMYK 的 K 暫放在 Alpha 的位置，下面再換算
                dst[x * 4 + ch] = v;
            }
        }
    }
    for px in out.as_chunks_mut::<4>().0 {
        match mode {
            3 => {}
            4 => {
                // PSD 的 CMYK 以反相存放（255 = 沒有墨水），不做色彩管理，用簡單公式換成 RGB
                let k = px[3] as u32;
                for v in &mut px[..3] {
                    *v = ((*v as u32 * k + 127) / 255) as u8;
                }
            }
            2 => {
                let i = px[0] as usize;
                px[..3].copy_from_slice(&[color_data[i], color_data[256 + i], color_data[512 + i]]);
            }
            _ => {
                px[1] = px[0];
                px[2] = px[0];
            }
        }
        px[3] = 255;
    }
    image::RgbaImage::from_raw(width, height, out).ok_or_else(|| PSD_DAMAGED.to_string())
}

/// 從磁碟上的 PSD / PSB 只讀出解合成圖需要的部分，組成一份精簡但格式正確的 PSD
/// （影像資源與圖層區的長度改為 0），交給 [`decode_psd`] 解碼。
///
/// PSD 原始檔大部分是圖層資料（數百 MB 很常見），閱讀器只用最後面的合成圖。
/// 直接跳過圖層區，讀檔量與記憶體只跟合成圖有關；`max_bytes` 限制的是實際讀進來的量。
pub fn read_psd_compact<R: std::io::Read + std::io::Seek>(
    r: &mut R,
    max_bytes: u64,
) -> Result<Vec<u8>, String> {
    use std::io::{Read, SeekFrom};
    let io = |_| PSD_DAMAGED.to_string();
    let mut header = [0u8; 26];
    r.read_exact(&mut header).map_err(io)?;
    if &header[0..4] != b"8BPS" {
        return Err(PSD_DAMAGED.to_string());
    }
    let psb = match u16::from_be_bytes([header[4], header[5]]) {
        1 => false,
        2 => true,
        _ => return Err(PSD_DAMAGED.to_string()),
    };
    let read_u32 = |r: &mut R| -> Result<u32, String> {
        let mut b = [0u8; 4];
        r.read_exact(&mut b).map_err(io)?;
        Ok(u32::from_be_bytes(b))
    };
    // 色彩表只有索引色（768 位元組）與雙色調會用到，正常不會很大
    let color_len = read_u32(r)?;
    if color_len > 1 << 20 {
        return Err(PSD_DAMAGED.to_string());
    }
    let mut out = Vec::with_capacity(26 + 4 + color_len as usize + 12);
    out.extend_from_slice(&header);
    out.extend_from_slice(&color_len.to_be_bytes());
    let mut color = vec![0u8; color_len as usize];
    r.read_exact(&mut color).map_err(io)?;
    out.extend_from_slice(&color);
    let resources_len = read_u32(r)?;
    r.seek(SeekFrom::Current(resources_len as i64))
        .map_err(io)?;
    let layers_len = if psb {
        let mut b = [0u8; 8];
        r.read_exact(&mut b).map_err(io)?;
        u64::from_be_bytes(b)
    } else {
        read_u32(r)? as u64
    };
    let layers_len = i64::try_from(layers_len).map_err(|_| PSD_DAMAGED.to_string())?;
    r.seek(SeekFrom::Current(layers_len)).map_err(io)?;
    out.extend_from_slice(&0u32.to_be_bytes()); // 影像資源：空
    if psb {
        out.extend_from_slice(&0u64.to_be_bytes()); // 圖層區：空
    } else {
        out.extend_from_slice(&0u32.to_be_bytes());
    }
    let start = out.len();
    r.take(max_bytes + 1).read_to_end(&mut out).map_err(io)?;
    if (out.len() - start) as u64 > max_bytes {
        return Err("檔案太大，已略過".to_string());
    }
    Ok(out)
}

/// PackBits 解壓縮一列；輸出長度必須剛好等於一列，多或少都當成損毀
fn unpack_bits(mut input: &[u8], out: &mut [u8]) -> Result<(), String> {
    let mut o = 0;
    while let Some((&n, rest)) = input.split_first() {
        input = rest;
        let n = n as i8;
        if n >= 0 {
            let len = n as usize + 1;
            if input.len() < len || o + len > out.len() {
                return Err(PSD_DAMAGED.to_string());
            }
            out[o..o + len].copy_from_slice(&input[..len]);
            input = &input[len..];
            o += len;
        } else if n != -128 {
            let len = 1 - n as isize;
            let len = len as usize;
            let (&v, rest) = input.split_first().ok_or_else(|| PSD_DAMAGED.to_string())?;
            input = rest;
            if o + len > out.len() {
                return Err(PSD_DAMAGED.to_string());
            }
            out[o..o + len].fill(v);
            o += len;
        }
    }
    if o != out.len() {
        return Err(PSD_DAMAGED.to_string());
    }
    Ok(())
}

const JXL_DAMAGED: &str = "JPEG XL 檔案損毀或不支援";

/// 解 JPEG XL 的第一個畫格（動畫只取第一格）。
/// 記憶體用 jxl-oxide 的配置追蹤器限制，讀完檔頭先檢查尺寸再繪製。
pub fn decode_jxl(
    data: &[u8],
    max_side: u32,
    max_pixels: u64,
    max_alloc: usize,
) -> Result<image::RgbaImage, String> {
    use jxl_oxide::{AllocTracker, JxlImage, JxlThreadPool, PixelFormat};
    // 已經在背景解碼執行緒裡，不再另開執行緒池
    let jxl = JxlImage::builder()
        .pool(JxlThreadPool::none())
        .alloc_tracker(AllocTracker::with_limit(max_alloc))
        .read(std::io::Cursor::new(data))
        .map_err(|_| JXL_DAMAGED.to_string())?;
    let (width, height) = (jxl.width(), jxl.height());
    if width == 0 || height == 0 {
        return Err(JXL_DAMAGED.to_string());
    }
    if width > max_side || height > max_side || width as u64 * height as u64 > max_pixels {
        return Err(format!("圖片尺寸過大（{width}×{height}），已略過"));
    }
    let format = jxl.pixel_format();
    if matches!(format, PixelFormat::Cmyk | PixelFormat::Cmyka) {
        return Err(JXL_DAMAGED.to_string());
    }
    if jxl.num_loaded_keyframes() == 0 {
        return Err(JXL_DAMAGED.to_string());
    }
    let render = jxl.render_frame(0).map_err(|_| JXL_DAMAGED.to_string())?;
    let mut stream = render.stream();
    // 影像方向由編碼本身決定（stream 已套用），寬高要以 stream 為準
    let (w, h, ch) = (stream.width(), stream.height(), stream.channels() as usize);
    if !(1..=4).contains(&ch) || w as u64 * h as u64 > max_pixels {
        return Err(JXL_DAMAGED.to_string());
    }
    let mut buf = vec![0u8; w as usize * h as usize * ch];
    if stream.write_to_buffer(&mut buf) != buf.len() {
        return Err(JXL_DAMAGED.to_string());
    }
    let mut out = image::RgbaImage::new(w, h);
    for (dst, src) in out.pixels_mut().zip(buf.chunks_exact(ch)) {
        dst.0 = match ch {
            1 => [src[0], src[0], src[0], 255],
            2 => [src[0], src[0], src[0], src[1]],
            3 => [src[0], src[1], src[2], 255],
            _ => [src[0], src[1], src[2], src[3]],
        };
    }
    Ok(out)
}

const CLIP_NO_PREVIEW: &str = "CLIP 檔案沒有可顯示的預覽圖";

/// 從 CLIP STUDIO PAINT 的 .clip 檔取出畫布預覽圖（PNG / JPEG 的位元組）。
///
/// .clip 是一連串 CHNK 區塊，其中 SQLi 區塊是一個 SQLite 資料庫，
/// 資料庫的 CanvasPreview 表存著軟體存檔時合成好的整張畫布。
/// 圖層本身是軟體私有的壓縮格式，自己合成不可靠，所以只顯示這張預覽圖；
/// 它的解析度可能比原畫布低。
pub fn clip_preview(data: &[u8], max_bytes: u64) -> Result<Vec<u8>, String> {
    let sqlite = clip_sqlite_chunk(data).ok_or_else(|| CLIP_NO_PREVIEW.to_string())?;
    // rusqlite 只能開檔案，把資料庫寫到暫存檔（自動刪除），以唯讀方式開啟
    let mut tmp = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
    std::io::Write::write_all(&mut tmp, sqlite).map_err(|e| e.to_string())?;
    let conn = rusqlite::Connection::open_with_flags(
        tmp.path(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| CLIP_NO_PREVIEW.to_string())?;
    // 先只讀尺寸與長度挑出最大的一張，再讀那一張的內容，避免把每張預覽都載入記憶體
    let mut stmt = conn
        .prepare(
            "SELECT rowid, ImageWidth, ImageHeight, length(ImageData) FROM CanvasPreview \
             WHERE typeof(ImageData) = 'blob'",
        )
        .map_err(|_| CLIP_NO_PREVIEW.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                r.get::<_, i64>(3)?,
            ))
        })
        .map_err(|_| CLIP_NO_PREVIEW.to_string())?;
    let best = rows
        .filter_map(Result::ok)
        .filter(|&(_, _, _, len)| len > 0 && len as u64 <= max_bytes)
        .max_by_key(|&(_, w, h, _)| w.max(0).saturating_mul(h.max(0)))
        .ok_or_else(|| CLIP_NO_PREVIEW.to_string())?;
    conn.query_row(
        "SELECT ImageData FROM CanvasPreview WHERE rowid = ?1",
        [best.0],
        |r| r.get::<_, Vec<u8>>(0),
    )
    .map_err(|_| CLIP_NO_PREVIEW.to_string())
}

/// 從磁碟上的 .clip 只讀出 SQLite 區塊，組成一份只有這個區塊的精簡 .clip，交給 [`clip_preview`]。
///
/// .clip 大部分是圖層資料（Exta 區塊，常有數十到數百 MB），預覽圖只在 SQLite 區塊裡；
/// 逐一讀區塊標頭並跳過其他區塊，`max_bytes` 限制的是 SQLite 區塊的大小。
pub fn read_clip_compact<R: std::io::Read + std::io::Seek>(
    r: &mut R,
    max_bytes: u64,
) -> Result<Vec<u8>, String> {
    use std::io::{Read, SeekFrom};
    let missing = |_| CLIP_NO_PREVIEW.to_string();
    let mut header = [0u8; 24];
    r.read_exact(&mut header).map_err(missing)?;
    if !header.starts_with(b"CSFCHUNK") {
        return Err(CLIP_NO_PREVIEW.to_string());
    }
    let mut chunk = [0u8; 16];
    loop {
        r.read_exact(&mut chunk).map_err(missing)?;
        if &chunk[0..4] != b"CHNK" {
            return Err(CLIP_NO_PREVIEW.to_string());
        }
        let size = u64::from_be_bytes(chunk[8..16].try_into().expect("8 位元組"));
        if &chunk[4..8] == b"SQLi" {
            if size > max_bytes {
                return Err("檔案太大，已略過".to_string());
            }
            let mut out = Vec::with_capacity(40 + size as usize);
            out.extend_from_slice(b"CSFCHUNK");
            out.extend_from_slice(&[0; 16]);
            out.extend_from_slice(&chunk);
            let start = out.len();
            r.take(size).read_to_end(&mut out).map_err(missing)?;
            if (out.len() - start) as u64 != size {
                return Err(CLIP_NO_PREVIEW.to_string());
            }
            return Ok(out);
        }
        let skip = i64::try_from(size).map_err(|_| CLIP_NO_PREVIEW.to_string())?;
        r.seek(SeekFrom::Current(skip)).map_err(missing)?;
    }
}

/// 找出 .clip 裡 SQLite 資料庫那一段（CHNKSQLi 區塊的內容）
fn clip_sqlite_chunk(data: &[u8]) -> Option<&[u8]> {
    // 檔頭：CSFCHUNK + 檔案長度 (u64) + 第一個區塊的位置 (u64)
    if !data.starts_with(b"CSFCHUNK") {
        return None;
    }
    let mut pos = 24usize;
    while let Some(head) = data.get(pos..pos.checked_add(16)?) {
        if &head[0..4] != b"CHNK" {
            return None;
        }
        let size = u64::from_be_bytes(head[8..16].try_into().ok()?);
        let start = pos + 16;
        let end = start.checked_add(usize::try_from(size).ok()?)?;
        let body = data.get(start..end)?;
        if &head[4..8] == b"SQLi" {
            return body.starts_with(b"SQLite format 3\0").then_some(body);
        }
        pos = end;
    }
    None
}

// ---------------------------------------------------------------------------
// SVG / SVGZ：usvg 解析、resvg 繪製
// ---------------------------------------------------------------------------

const SVG_FAILED: &str = "SVG 檔案損毀或不支援";
const SVG_TOO_LARGE: &str = "檔案太大，已略過";
/// 判斷是不是 SVG 時最多看開頭這麼多位元組（svgz 也只解開這麼多）
const SVG_SNIFF_BYTES: usize = 16 << 10;
/// 解析時允許的最大巢狀深度（含 `<use>` 展開）。usvg 預設 1024；
/// 真實檔案很少超過幾十層，壓低可以減少遞迴深度與巢狀圖層佔用的記憶體
const SVG_MAX_DEPTH: u32 = 256;
/// 解析與繪製都是遞迴，深層巢狀的檔案在預設 2 MiB 的執行緒堆疊上可能溢位；
/// 堆疊溢位會直接結束程式（catch_unwind 攔不到），所以另開一條大堆疊的執行緒來做
const SVG_STACK_BYTES: usize = 64 << 20;
/// 向量圖放大不會糊：小圖示先放大到長邊至少這麼多像素再繪製，符合視窗顯示時才清楚
const SVG_MIN_LONG_SIDE: f32 = 2048.0;
/// 長邊最多繪製到這麼多像素；再大的畫布只會浪費記憶體，顯示時也會縮小
const SVG_MAX_LONG_SIDE: f32 = 8192.0;

/// 文字開頭（跳過 BOM、空白、`<?xml ?>`、註解、DOCTYPE）的第一個元素是 `<svg` 就是 SVG。
/// 不只找字串裡有沒有 `<svg`，避免把內嵌 SVG 的 HTML 當成圖片。
/// gzip 壓縮的 svgz 只解開開頭一小段來判斷。
pub fn is_svg(b: &[u8]) -> bool {
    use std::io::Read;
    if b.starts_with(&[0x1F, 0x8B]) {
        let mut head = Vec::with_capacity(SVG_SNIFF_BYTES);
        // 只要開頭；後面讀不到或資料毀損都不影響判斷
        let _ = flate2::read::GzDecoder::new(b)
            .take(SVG_SNIFF_BYTES as u64)
            .read_to_end(&mut head);
        return svg_text_head(&head);
    }
    svg_text_head(&b[..b.len().min(SVG_SNIFF_BYTES)])
}

fn svg_text_head(b: &[u8]) -> bool {
    /// 跳過到 `end` 之後；找不到（開頭這段裡沒結束）就當成不是 SVG
    fn skip_past<'a>(s: &'a [u8], end: &[u8]) -> Option<&'a [u8]> {
        let i = s.windows(end.len()).position(|w| w == end)?;
        Some(&s[i + end.len()..])
    }
    let mut s = b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b);
    loop {
        s = s.trim_ascii_start();
        let next = if s.starts_with(b"<?") {
            skip_past(s, b"?>")
        } else if s.starts_with(b"<!--") {
            skip_past(s, b"-->")
        } else if s.len() >= 9 && s[..9].eq_ignore_ascii_case(b"<!DOCTYPE") {
            // DOCTYPE 可能帶 [ ... ] 內部子集（裡面可以有 >），要跳過整個子集
            let gt = s.iter().position(|&c| c == b'>');
            let bracket = s.iter().position(|&c| c == b'[');
            match (bracket, gt) {
                (Some(br), Some(gt)) if br < gt => {
                    skip_past(&s[br..], b"]").and_then(|rest| skip_past(rest, b">"))
                }
                (_, Some(gt)) => Some(&s[gt + 1..]),
                _ => None,
            }
        } else {
            break;
        };
        match next {
            Some(rest) => s = rest,
            None => return false,
        }
    }
    // 根元素 `<svg` 或帶命名空間前綴的 `<svg:svg`，後面必須接空白、`>` 或 `/`
    let rest = s
        .strip_prefix(b"<svg:svg")
        .or_else(|| s.strip_prefix(b"<svg"));
    matches!(rest.and_then(|r| r.first()), Some(c) if c.is_ascii_whitespace() || *c == b'>' || *c == b'/')
}

/// 把 SVG（或 svgz）繪製成點陣圖。
/// - 不讀取任何外部檔案或網址，只接受內嵌（data URL）的圖片；
/// - 內嵌點陣圖先看檔頭宣告的尺寸，單張與合計都受像素上限限制，避免小檔案宣告巨大尺寸吃光記憶體；
/// - 畫布大小依長邊上下限、`max_side`、`max_pixels` 決定，再依巢狀圖層數估計記憶體，
///   超過 `max_alloc` 就降低繪製解析度，而不是整張失敗；
/// - 背景填白：SVG 多半是透明底的黑色線條，放在深色主題的背景上會看不見，和瀏覽器的顯示一致。
pub fn decode_svg(
    data: &[u8],
    max_text_bytes: u64,
    max_side: u32,
    max_pixels: u64,
    max_alloc: u64,
) -> Result<image::RgbaImage, String> {
    use std::io::Read;
    let text = if data.starts_with(&[0x1F, 0x8B]) {
        // svgz：解壓縮後的大小也要受限，防止壓縮炸彈
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(data)
            .take(max_text_bytes + 1)
            .read_to_end(&mut out)
            .map_err(|_| SVG_FAILED.to_string())?;
        out
    } else {
        data.to_vec()
    };
    if text.len() as u64 > max_text_bytes {
        return Err(SVG_TOO_LARGE.to_string());
    }
    std::thread::Builder::new()
        .name("svg-render".into())
        .stack_size(SVG_STACK_BYTES)
        .spawn(move || render_svg(&text, max_side, max_pixels, max_alloc))
        .map_err(|_| SVG_FAILED.to_string())?
        .join()
        .unwrap_or_else(|_| Err(SVG_FAILED.to_string()))
}

/// 系統字型只在第一次遇到 SVG 文字時載入一次（字型檔以 mmap 讀取，不整個載入記憶體），之後共用
fn svg_fonts() -> &'static usvg::FontdbResolver {
    static FONTS: std::sync::OnceLock<usvg::FontdbResolver> = std::sync::OnceLock::new();
    FONTS.get_or_init(usvg::FontdbResolver::system)
}

fn render_svg(
    text: &[u8],
    max_side: u32,
    max_pixels: u64,
    max_alloc: u64,
) -> Result<image::RgbaImage, String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    let text = std::str::from_utf8(text).map_err(|_| SVG_FAILED.to_string())?;
    let opt = usvg::Options {
        max_depth: SVG_MAX_DEPTH,
        ..Default::default()
    };
    // 內嵌點陣圖合計的像素預算：解碼後每像素 4 位元組，與單張解碼的記憶體上限相同
    let raster_budget = AtomicU64::new(max_alloc / 4);
    let default_data = usvg::ImageHrefResolver::default_data_resolver();
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(|mime, data, opts, resolvers| {
                if let Ok(format) = image::guess_format(&data) {
                    if matches!(
                        format,
                        image::ImageFormat::Png
                            | image::ImageFormat::Jpeg
                            | image::ImageFormat::Gif
                            | image::ImageFormat::WebP
                    ) {
                        let (w, h) = image::ImageReader::with_format(
                            std::io::Cursor::new(&data[..]),
                            format,
                        )
                        .into_dimensions()
                        .ok()?;
                        let pixels = w as u64 * h as u64;
                        if w > max_side || h > max_side || pixels > max_pixels {
                            return None;
                        }
                        // 預算不夠就略過這張內嵌圖，其餘內容照常繪製
                        raster_budget
                            .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                                left.checked_sub(pixels)
                            })
                            .ok()?;
                    }
                }
                // 巢狀 SVG 也走這裡：usvg 會用同一組 resolver 解析它，上面的檢查一樣適用
                default_data(mime, data, opts, resolvers)
            }),
            // 不讀外部檔案（usvg 預設會依路徑讀本機檔案）也不連網
            resolve_string: Box::new(|_, _, _| None),
        },
        font: svg_fonts(),
    };
    let tree = usvg::Tree::from_str(text, &opt, &resolvers).map_err(|_| SVG_FAILED.to_string())?;

    let size = tree.size();
    let (w, h) = (size.width(), size.height());
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return Err(SVG_FAILED.to_string());
    }
    let long = w.max(h);
    let mut scale = (SVG_MIN_LONG_SIDE / long).max(1.0);
    scale = scale
        .min(SVG_MAX_LONG_SIDE / long)
        .min(max_side as f32 / long);
    let pixels_at = |s: f32| (w * s).ceil().max(1.0) as f64 * (h * s).ceil().max(1.0) as f64;
    if pixels_at(scale) > max_pixels as f64 {
        scale *= (max_pixels as f64 / pixels_at(scale)).sqrt() as f32;
    }
    // resvg 每一層需要獨立合成的群組（透明度、遮罩、濾鏡等）都會配置一張畫布大小的圖層，
    // 巢狀時同時存在。依最深的層數估計記憶體，超過上限就降低解析度
    let layers = 1.0 + f64::from(svg_layer_depth(tree.root()));
    let bytes_at = |s: f32| pixels_at(s) * 4.0 * layers;
    if bytes_at(scale) > max_alloc as f64 {
        // 開根號後無條件捨去可能還差一點，多乘 0.99 留餘裕
        scale *= ((max_alloc as f64 / bytes_at(scale)).sqrt() * 0.99) as f32;
    }
    let pw = (w * scale).ceil().max(1.0) as u32;
    let ph = (h * scale).ceil().max(1.0) as u32;

    let mut pixmap = tiny_skia::Pixmap::new(pw, ph).ok_or_else(|| SVG_FAILED.to_string())?;
    pixmap.fill(tiny_skia::Color::WHITE);
    let transform = tiny_skia::Transform::from_scale(pw as f32 / w, ph as f32 / h);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    // 底色是不透明的白色，畫完每個像素的 alpha 都是 255，預乘 alpha 的資料可以直接當一般 RGBA 用
    image::RgbaImage::from_raw(pw, ph, pixmap.take()).ok_or_else(|| SVG_FAILED.to_string())
}

/// 繪製時最多同時存在幾張「畫布大小」的圖層（不含最底下的畫布本身）
fn svg_layer_depth(group: &usvg::Group) -> u32 {
    fn mask_depth(mask: &usvg::Mask) -> u32 {
        1 + svg_layer_depth(mask.root()).max(mask.mask().map_or(0, mask_depth))
    }
    let own = u32::from(group.should_isolate());
    // 遮罩、裁切路徑會在群組的圖層之外再配置一張，和子項目的圖層不同時存在，取最大值即可
    let mut deepest = group.mask().map_or(0, mask_depth);
    if let Some(clip) = group.clip_path() {
        deepest = deepest.max(1 + svg_layer_depth(clip.root()));
    }
    for node in group.children() {
        let depth = match node {
            usvg::Node::Group(g) => svg_layer_depth(g),
            usvg::Node::Text(t) => svg_layer_depth(t.flattened()),
            // 巢狀 SVG 先畫到一張畫布大小的暫存圖層
            usvg::Node::Image(image) => match image.kind() {
                usvg::ImageKind::SVG(tree) => 1 + svg_layer_depth(tree.root()),
                _ => 0,
            },
            usvg::Node::Path(path) => {
                let paints = [
                    path.fill().map(|f| f.paint()),
                    path.stroke().map(|s| s.paint()),
                ];
                paints
                    .into_iter()
                    .flatten()
                    .map(|paint| match paint {
                        usvg::Paint::Pattern(pattern) => 1 + svg_layer_depth(pattern.root()),
                        _ => 0,
                    })
                    .max()
                    .unwrap_or(0)
            }
        };
        deepest = deepest.max(depth);
    }
    own + deepest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_known_signatures() {
        assert_eq!(sniff(b"\xFF\xD8\xFF\xE0xx"), Some(ImgFormat::Jpeg));
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\nxxxx"), Some(ImgFormat::Png));
        assert_eq!(sniff(b"II*\0xxxx"), Some(ImgFormat::Tiff));
        assert_eq!(sniff(b"MM\0*xxxx"), Some(ImgFormat::Tiff));
        assert_eq!(sniff(b"8BPS\0\x01"), Some(ImgFormat::Psd));
        assert_eq!(sniff(b"CSFCHUNK\0\0"), Some(ImgFormat::Clip));
        assert_eq!(sniff(&[0xFF, 0x0A, 0xFA]), Some(ImgFormat::Jxl));
        let mut avif = vec![0, 0, 0, 0x1C];
        avif.extend_from_slice(b"ftypavif\0\0\0\0avifmif1miaf");
        assert_eq!(sniff(&avif), Some(ImgFormat::Avif));
        // 相容品牌裡才有 avif 也算
        let mut avif2 = vec![0, 0, 0, 0x18];
        avif2.extend_from_slice(b"ftypmif1\0\0\0\0mif1avif");
        assert_eq!(sniff(&avif2), Some(ImgFormat::Avif));
        // HEIC 不算 AVIF
        let mut heic = vec![0, 0, 0, 0x18];
        heic.extend_from_slice(b"ftypheic\0\0\0\0mif1heic");
        assert_eq!(sniff(&heic), None);
        assert_eq!(sniff(b"hello"), None);
        assert_eq!(sniff(b""), None);
    }

    /// 組一個最小的 PSD：檔頭 + 空的色彩表／資源／圖層區 + 影像資料
    fn psd(channels: u16, w: u32, h: u32, depth: u16, mode: u16, body: &[u8]) -> Vec<u8> {
        let mut v = b"8BPS\0\x01\0\0\0\0\0\0".to_vec();
        v.extend_from_slice(&channels.to_be_bytes());
        v.extend_from_slice(&h.to_be_bytes());
        v.extend_from_slice(&w.to_be_bytes());
        v.extend_from_slice(&depth.to_be_bytes());
        v.extend_from_slice(&mode.to_be_bytes());
        v.extend_from_slice(&[0; 12]); // 色彩表、影像資源、圖層區的長度都是 0
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn decodes_raw_and_rle_rgb_psd() {
        // 2×1 RGB，未壓縮：R 平面、G 平面、B 平面
        let mut body = vec![0, 0];
        body.extend_from_slice(&[255, 0, 0, 255, 0, 0]);
        let img = decode_psd(&psd(3, 2, 1, 8, 3, &body), 100, 10_000, 1 << 30).unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(1, 0).0, [0, 255, 0, 255]);
        // 同一張圖用 RLE：每個色版一列，長度表 3 個 u16
        let mut body = vec![0, 1, 0, 3, 0, 3, 0, 3];
        body.extend_from_slice(&[1, 255, 0]); // 字面 2 個位元組
        body.extend_from_slice(&[1, 0, 255]);
        body.extend_from_slice(&[0xFF, 0]); // 重複 2 次的 0
        body.push(0x80); // -128 是「不做事」，補成 3 位元組的長度
        let img = decode_psd(&psd(3, 2, 1, 8, 3, &body), 100, 10_000, 1 << 30).unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(1, 0).0, [0, 255, 0, 255]);
    }

    #[test]
    fn decodes_gray_16bit_cmyk_and_bitmap() {
        let img = decode_psd(&psd(1, 1, 1, 16, 1, &[0, 0, 0x80, 0x12]), 10, 100, 1 << 30).unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [0x80, 0x80, 0x80, 255]);
        // CMYK 反相存放：全 255 是白，K=0 是黑
        let img = decode_psd(
            &psd(4, 1, 1, 8, 4, &[0, 0, 255, 255, 255, 255]),
            10,
            100,
            1 << 30,
        )
        .unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [255, 255, 255, 255]);
        let img = decode_psd(
            &psd(4, 1, 1, 8, 4, &[0, 0, 255, 255, 255, 0]),
            10,
            100,
            1 << 30,
        )
        .unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [0, 0, 0, 255]);
        // 點陣圖：1 是黑；第 2 個像素是 0（白）
        let img = decode_psd(&psd(1, 2, 1, 1, 0, &[0, 0, 0b1000_0000]), 10, 100, 1 << 30).unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [0, 0, 0, 255]);
        assert_eq!(img.get_pixel(1, 0).0, [255, 255, 255, 255]);
    }

    #[test]
    fn rejects_damaged_oversized_and_unsupported_psd() {
        // 資料不足
        assert!(decode_psd(&psd(3, 2, 2, 8, 3, &[0, 0, 1, 2]), 100, 10_000, 1 << 30).is_err());
        // 尺寸超過上限：在配置記憶體之前就拒絕
        let huge = psd(3, 60_000, 60_000, 8, 3, &[0, 0]);
        let err = decode_psd(&huge, 20_000, 80_000_000, 1 << 30).unwrap_err();
        assert!(err.contains("圖片尺寸過大"));
        // 尺寸在單邊與總像素上限內，但輸出超過記憶體上限
        let wide = psd(3, 100, 100, 8, 3, &[0, 0]);
        let err = decode_psd(&wide, 1000, 1_000_000, 100 * 100 * 4 - 1).unwrap_err();
        assert!(err.contains("圖片尺寸過大"));
        // Lab 模式不支援
        assert_eq!(
            decode_psd(&psd(3, 1, 1, 8, 9, &[0, 0, 1, 2, 3]), 10, 100, 1 << 30).unwrap_err(),
            PSD_UNSUPPORTED
        );
        // RLE 長度表指到檔案外
        let body = [0, 1, 0xFF, 0xFF];
        assert!(decode_psd(&psd(1, 1, 1, 8, 1, &body), 10, 100, 1 << 30).is_err());
        // RLE 解出的長度和一列不符
        let body = [0, 1, 0, 2, 0xFE, 7];
        assert!(decode_psd(&psd(1, 1, 1, 8, 1, &body), 10, 100, 1 << 30).is_err());
    }

    #[test]
    fn finds_sqlite_chunk_in_clip_container() {
        let mut clip = b"CSFCHUNK".to_vec();
        clip.extend_from_slice(&[0; 16]);
        clip.extend_from_slice(b"CHNKHead");
        clip.extend_from_slice(&4u64.to_be_bytes());
        clip.extend_from_slice(&[1, 2, 3, 4]);
        clip.extend_from_slice(b"CHNKSQLi");
        let db = b"SQLite format 3\0rest";
        clip.extend_from_slice(&(db.len() as u64).to_be_bytes());
        clip.extend_from_slice(db);
        assert_eq!(clip_sqlite_chunk(&clip), Some(&db[..]));
        // 區塊長度超出檔案
        let mut bad = clip.clone();
        let n = bad.len();
        bad.truncate(n - 3);
        assert_eq!(clip_sqlite_chunk(&bad), None);
        assert_eq!(clip_sqlite_chunk(b"CSFCHUNK"), None);
        assert!(clip_preview(b"CSFCHUNKxxxxxxxx", 1 << 20).is_err());
    }

    #[test]
    fn reads_largest_canvas_preview_from_clip_database() {
        // 用 SQLite 做一個有兩張預覽的假資料庫，包進 .clip 容器
        let tmp = tempfile::NamedTempFile::new().unwrap();
        {
            let conn = rusqlite::Connection::open(tmp.path()).unwrap();
            conn.execute_batch(
                "CREATE TABLE CanvasPreview (ImageWidth INTEGER, ImageHeight INTEGER, ImageData BLOB);
                 INSERT INTO CanvasPreview VALUES (10, 10, x'0102');
                 INSERT INTO CanvasPreview VALUES (100, 50, x'0A0B0C');",
            )
            .unwrap();
        }
        let db = std::fs::read(tmp.path()).unwrap();
        let mut clip = b"CSFCHUNK".to_vec();
        clip.extend_from_slice(&[0; 16]);
        clip.extend_from_slice(b"CHNKSQLi");
        clip.extend_from_slice(&(db.len() as u64).to_be_bytes());
        clip.extend_from_slice(&db);
        assert_eq!(
            clip_preview(&clip, 1 << 20).unwrap(),
            vec![0x0A, 0x0B, 0x0C]
        );
        // 超過大小上限的預覽不取
        assert_eq!(clip_preview(&clip, 2).unwrap(), vec![1, 2]);
    }

    #[test]
    fn rejects_garbage_jxl() {
        assert!(decode_jxl(&[0xFF, 0x0A, 1, 2, 3], 100, 10_000, 1 << 20).is_err());
    }

    #[test]
    fn compact_psd_skips_resources_and_layers() {
        // 2×1 RGB，帶有影像資源與圖層區，精簡後要能解出同一張圖
        let mut v = b"8BPS\0\x01\0\0\0\0\0\0\0\x03".to_vec();
        v.extend_from_slice(&1u32.to_be_bytes());
        v.extend_from_slice(&2u32.to_be_bytes());
        v.extend_from_slice(&8u16.to_be_bytes());
        v.extend_from_slice(&3u16.to_be_bytes());
        v.extend_from_slice(&0u32.to_be_bytes()); // 色彩表
        v.extend_from_slice(&5u32.to_be_bytes()); // 影像資源 5 位元組
        v.extend_from_slice(&[9; 5]);
        v.extend_from_slice(&7u32.to_be_bytes()); // 圖層區 7 位元組
        v.extend_from_slice(&[8; 7]);
        v.extend_from_slice(&[0, 0, 255, 0, 0, 255, 0, 0]);
        let compact = read_psd_compact(&mut std::io::Cursor::new(&v), 1 << 20).unwrap();
        assert_eq!(compact.len(), v.len() - 12);
        let img = decode_psd(&compact, 100, 10_000, 1 << 30).unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(1, 0).0, [0, 255, 0, 255]);
        // 合成圖超過讀取上限
        assert!(read_psd_compact(&mut std::io::Cursor::new(&v), 4).is_err());
        // 圖層區長度指到檔案外：之後讀不到任何合成圖資料，解碼時當成損毀
        let mut bad = v.clone();
        bad[39..43].copy_from_slice(&0x7FFF_FFFFu32.to_be_bytes());
        let compact = read_psd_compact(&mut std::io::Cursor::new(&bad), 1 << 20).unwrap();
        assert!(decode_psd(&compact, 100, 10_000, 1 << 30).is_err());
    }

    #[test]
    fn compact_clip_keeps_only_sqlite_chunk() {
        let mut clip = b"CSFCHUNK".to_vec();
        clip.extend_from_slice(&[0; 16]);
        clip.extend_from_slice(b"CHNKExta");
        clip.extend_from_slice(&6u64.to_be_bytes());
        clip.extend_from_slice(&[7; 6]);
        clip.extend_from_slice(b"CHNKSQLi");
        let db = b"SQLite format 3\0rest";
        clip.extend_from_slice(&(db.len() as u64).to_be_bytes());
        clip.extend_from_slice(db);
        clip.extend_from_slice(b"CHNKFoot\0\0\0\0\0\0\0\0");
        let compact = read_clip_compact(&mut std::io::Cursor::new(&clip), 1 << 20).unwrap();
        assert_eq!(compact.len(), 24 + 16 + db.len());
        assert_eq!(clip_sqlite_chunk(&compact), Some(&db[..]));
        // SQLite 區塊超過上限
        assert!(read_clip_compact(&mut std::io::Cursor::new(&clip), 4).is_err());
        // 區塊被截斷
        let cut = &clip[..clip.len() - 20];
        assert!(read_clip_compact(&mut std::io::Cursor::new(cut), 1 << 20).is_err());
    }

    // ---- SVG ----

    const ALLOC: u64 = 384 << 20;

    fn svg(text: &str) -> Result<image::RgbaImage, String> {
        decode_svg(text.as_bytes(), 64 << 20, 20_000, 80_000_000, ALLOC)
    }

    fn gzip(data: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(data).unwrap();
        enc.finish().unwrap()
    }

    fn base64(data: &[u8]) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for c in data.chunks(3) {
            let n = (u32::from(c[0]) << 16)
                | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
                | u32::from(*c.get(2).unwrap_or(&0));
            for i in 0..4 {
                if i <= c.len() {
                    out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    /// 1×1 的紅色 PNG，再把 IHDR 改成宣告的尺寸（CRC 重新計算，檔頭看起來完全正常）
    fn png_claiming(w: u32, h: u32) -> Vec<u8> {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        png[16..20].copy_from_slice(&w.to_be_bytes());
        png[20..24].copy_from_slice(&h.to_be_bytes());
        let mut crc = flate2::Crc::new();
        crc.update(&png[12..29]);
        png[29..33].copy_from_slice(&crc.sum().to_be_bytes());
        png
    }

    #[test]
    fn sniffs_svg_only_when_root_is_svg() {
        let yes: &[&[u8]] = &[
            b"<svg xmlns='http://www.w3.org/2000/svg'/>",
            b"\xEF\xBB\xBF  <?xml version='1.0'?>\n<!-- Generator: x -->\n<svg>",
            b"<!DOCTYPE svg PUBLIC '-//W3C//DTD SVG 1.1//EN' [ <!ENTITY a 'b>c'> ]>\n<svg\n>",
            b"<svg:svg xmlns:svg='http://www.w3.org/2000/svg'/>",
        ];
        for b in yes {
            assert_eq!(
                sniff(b),
                Some(ImgFormat::Svg),
                "{}",
                String::from_utf8_lossy(b)
            );
        }
        assert_eq!(sniff(&gzip(yes[1])), Some(ImgFormat::Svg));
        let no: &[&[u8]] = &[
            b"<!DOCTYPE html><html><body><svg></svg></body></html>",
            b"<svgx>",
            b"hello <svg>",
            b"<!-- never closed <svg>",
        ];
        for b in no {
            assert_eq!(sniff(b), None, "{}", String::from_utf8_lossy(b));
        }
        assert_eq!(sniff(&gzip(b"plain text")), None);
    }

    #[test]
    fn renders_small_svg_upscaled_on_white() {
        let img = svg(
            "<svg xmlns='http://www.w3.org/2000/svg' width='20' height='10'>\
             <rect x='0' y='0' width='10' height='10' fill='#f00'/></svg>",
        )
        .unwrap();
        // 小圖放大到長邊 2048
        assert_eq!(img.dimensions(), (2048, 1024));
        assert_eq!(img.get_pixel(100, 500).0, [255, 0, 0, 255]);
        // 沒畫到的地方是白底
        assert_eq!(img.get_pixel(1900, 500).0, [255, 255, 255, 255]);
        // svgz 結果相同
        let z = gzip(
            b"<svg xmlns='http://www.w3.org/2000/svg' width='20' height='10'>\
              <rect width='10' height='10' fill='#f00'/></svg>",
        );
        let img = decode_svg(&z, 64 << 20, 20_000, 80_000_000, ALLOC).unwrap();
        assert_eq!(img.get_pixel(100, 500).0, [255, 0, 0, 255]);
    }

    #[test]
    fn huge_svg_canvas_is_capped() {
        let img = svg("<svg xmlns='http://www.w3.org/2000/svg' width='1000000' height='500000'/>")
            .unwrap();
        assert_eq!(img.dimensions(), (8192, 4096));
        // 像素上限比長邊上限嚴格時，依像素上限縮小
        let img = decode_svg(
            b"<svg xmlns='http://www.w3.org/2000/svg' width='4000' height='4000'/>",
            1 << 20,
            20_000,
            1_000_000,
            ALLOC,
        )
        .unwrap();
        assert!(img.width() as u64 * img.height() as u64 <= 1_000_000);
    }

    #[test]
    fn svg_does_not_read_external_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("red.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255]))
            .save(&path)
            .unwrap();
        let href = path.to_string_lossy().replace('\\', "/");
        let img = svg(&format!(
            "<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink' \
             width='10' height='10'><image width='10' height='10' xlink:href='{href}'/>\
             <image width='10' height='10' href='file:///{href}'/></svg>"
        ))
        .unwrap();
        assert_eq!(img.get_pixel(1024, 1024).0, [255, 255, 255, 255]);
    }

    #[test]
    fn svg_embedded_images_are_checked() {
        let doc = |png: &[u8]| {
            format!(
                "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'>\
                 <image width='10' height='10' href='data:image/png;base64,{}'/></svg>",
                base64(png)
            )
        };
        // 正常的內嵌圖片會畫出來
        let img = svg(&doc(&png_claiming(1, 1))).unwrap();
        assert_eq!(img.get_pixel(1024, 1024).0, [255, 0, 0, 255]);
        // 幾十位元組的 PNG 宣告 30000×30000：不解碼，其餘照常繪製
        let img = svg(&doc(&png_claiming(30_000, 30_000))).unwrap();
        assert_eq!(img.get_pixel(1024, 1024).0, [255, 255, 255, 255]);
        // 單張在上限內，但合計超過預算的不解碼
        let mut many =
            String::from("<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'>");
        let big = base64(&png_claiming(6_000, 6_000)); // 每張 3600 萬像素，第三張超過預算（約 1 億像素）
        for _ in 0..3 {
            many.push_str(&format!(
                "<image width='10' height='10' href='data:image/png;base64,{big}'/>"
            ));
        }
        many.push_str("</svg>");
        assert!(decode_svg(many.as_bytes(), 64 << 20, 20_000, 80_000_000, ALLOC).is_ok());
    }

    #[test]
    fn svgz_bomb_is_rejected() {
        let mut text = b"<svg xmlns='http://www.w3.org/2000/svg'>".to_vec();
        text.resize(4 << 20, b' ');
        let z = gzip(&text);
        assert!(z.len() < 64 << 10);
        assert_eq!(
            decode_svg(&z, 1 << 20, 20_000, 80_000_000, ALLOC).unwrap_err(),
            SVG_TOO_LARGE
        );
        // 未壓縮的也一樣受限
        assert_eq!(
            decode_svg(&text, 1 << 20, 20_000, 80_000_000, ALLOC).unwrap_err(),
            SVG_TOO_LARGE
        );
    }

    #[test]
    fn deep_or_layered_svg_is_safe() {
        // 超過巢狀深度上限：回報錯誤，不會堆疊溢位
        let deep = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'>{}{}</svg>",
            "<g>".repeat(5_000),
            "</g>".repeat(5_000)
        );
        assert!(svg(&deep).is_err());
        // 200 層各自半透明的群組：每層都要一張圖層，依估計的記憶體自動降低解析度
        let layered = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'>{}\
             <rect width='10' height='10' fill='#00f'/>{}</svg>",
            "<g opacity='0.99'>".repeat(200),
            "</g>".repeat(200)
        );
        let img = svg(&layered).unwrap();
        let bytes = img.width() as u64 * img.height() as u64 * 4 * 201;
        assert!(
            img.width() < 2048 && bytes <= ALLOC,
            "{:?}",
            img.dimensions()
        );
        // 自我參照的 <use> 不會無限展開
        let looped =
            "<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink'>\
                      <g id='a'><use xlink:href='#a'/></g></svg>";
        let _ = svg(looped);
    }

    #[test]
    fn rejects_garbage_svg() {
        assert!(svg("<svg xmlns='http://www.w3.org/2000/svg'><rect").is_err());
        assert!(decode_svg(b"<svg>\xFF\xFE</svg>", 1 << 20, 20_000, 80_000_000, ALLOC).is_err());
        assert!(decode_svg(&[0x1F, 0x8B, 1, 2, 3], 1 << 20, 20_000, 80_000_000, ALLOC).is_err());
    }
}
