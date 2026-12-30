//! DOCX 與 ODT 共用的 ZIP 容器讀取，以及 XML 小工具

use std::io::{Cursor, Read};

use roxmltree::Node;

use super::{encoding, DAMAGED, TOO_LARGE};

const MAX_XML_BYTES: u64 = 64 << 20;
const MAX_XML_NODES: u32 = 8_000_000;
const MAX_MEDIA_BYTES: u64 = 64 << 20;

pub struct Package {
    zip: zip::ZipArchive<Cursor<Vec<u8>>>,
}

impl Package {
    pub fn open(bytes: Vec<u8>) -> Result<Self, String> {
        let zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| DAMAGED.to_string())?;
        if zip.len() > crate::MAX_ARCHIVE_ENTRIES {
            return Err(TOO_LARGE.to_string());
        }
        Ok(Self { zip })
    }

    pub fn contains(&self, name: &str) -> bool {
        self.zip.index_for_name(name).is_some()
    }

    /// 讀取一個部件；不存在回傳 `Ok(None)`。上限以實際解壓縮出來的大小計算，不相信檔頭宣告。
    fn read(&mut self, name: &str, limit: u64) -> Result<Option<Vec<u8>>, String> {
        let Some(index) = self.zip.index_for_name(name) else {
            return Ok(None);
        };
        let file = self.zip.by_index(index).map_err(|_| DAMAGED.to_string())?;
        let mut out = Vec::new();
        file.take(limit + 1)
            .read_to_end(&mut out)
            .map_err(|_| DAMAGED.to_string())?;
        if out.len() as u64 > limit {
            return Err(TOO_LARGE.to_string());
        }
        Ok(Some(out))
    }

    pub fn xml(&mut self, name: &str) -> Result<Option<String>, String> {
        Ok(self
            .read(name, MAX_XML_BYTES)?
            .map(|bytes| encoding::decode_xml(&bytes)))
    }

    pub fn media(&mut self, name: &str) -> Option<Vec<u8>> {
        self.read(name, MAX_MEDIA_BYTES).ok().flatten()
    }
}

/// 不允許 DTD（roxmltree 預設），所以沒有外部實體與實體展開攻擊的問題
pub fn parse_xml(text: &str) -> Result<roxmltree::Document<'_>, String> {
    let options = roxmltree::ParsingOptions {
        nodes_limit: MAX_XML_NODES,
        ..Default::default()
    };
    roxmltree::Document::parse_with_options(text, options).map_err(|e| match e {
        roxmltree::Error::NodesLimitReached => TOO_LARGE.to_string(),
        _ => DAMAGED.to_string(),
    })
}

/// 只比對不含命名空間的名稱：Word 的「嚴格」與「轉換」格式命名空間不同，其餘相同
pub fn name<'a>(node: Node<'a, '_>) -> &'a str {
    node.tag_name().name()
}

pub fn attr<'a>(node: Node<'a, '_>, key: &str) -> Option<&'a str> {
    node.attributes()
        .find(|a| a.name() == key)
        .map(|a| a.value())
}

pub fn child<'a, 'i>(node: Node<'a, 'i>, key: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|n| n.is_element() && name(*n) == key)
}

pub fn elements<'a, 'i>(node: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(|n| n.is_element())
}
