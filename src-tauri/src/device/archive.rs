use super::{DeviceError, read};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    sync::atomic::AtomicBool,
    time::Instant,
};

const MAX_DIRECTORY: usize = 1024 * 1024;
const MAX_MEMBERS: usize = 256;
const MAX_XML: usize = 512 * 1024;

struct Member<'a> {
    name: &'a [u8],
    offset: u64,
    compressed: usize,
    size: usize,
    flags: u16,
    method: u16,
}

fn u16_at(bytes: &[u8], index: usize) -> u16 {
    u16::from_le_bytes(bytes[index..index + 2].try_into().unwrap())
}

fn u32_at(bytes: &[u8], index: usize) -> u32 {
    u32::from_le_bytes(bytes[index..index + 4].try_into().unwrap())
}

fn block(file: &mut File, offset: u64, length: usize) -> Result<Vec<u8>, DeviceError> {
    file.seek(SeekFrom::Start(offset))
        .map_err(|_| DeviceError::Unavailable)?;
    let mut bytes = vec![0; length];
    file.read_exact(&mut bytes)
        .map_err(|_| DeviceError::DecodeFailed)?;
    Ok(bytes)
}

pub(super) struct Directory {
    prefix: Vec<u8>,
    total: usize,
    offset: u64,
}

impl Directory {
    pub(super) fn read(file: &mut File, length: u64) -> Result<Self, DeviceError> {
        let tail_at = length.saturating_sub(65_557);
        let tail = block(file, tail_at, (length - tail_at) as usize)?;
        let (index, footer) = tail
            .windows(22)
            .enumerate()
            .rev()
            .find(|(index, entry)| {
                entry.starts_with(b"PK\x05\x06")
                    && index + 22 + usize::from(u16_at(entry, 20)) == tail.len()
            })
            .ok_or(DeviceError::DecodeFailed)?;
        let total = usize::from(u16_at(footer, 10));
        let size = u32_at(footer, 12) as usize;
        let offset = u64::from(u32_at(footer, 16));
        if u16_at(footer, 4) != 0
            || u16_at(footer, 6) != 0
            || u16_at(footer, 8) != u16_at(footer, 10)
            || total == usize::from(u16::MAX)
            || offset + size as u64 > tail_at + index as u64
        {
            return Err(DeviceError::UnsupportedResource);
        }
        Ok(Self {
            prefix: block(file, offset, size.min(MAX_DIRECTORY))?,
            total,
            offset,
        })
    }

    fn members(&self) -> impl Iterator<Item = Member<'_>> {
        let mut at = 0usize;
        (0..self.total.min(MAX_MEMBERS)).map_while(move |_| {
            let head = self.prefix.get(at..at + 46)?;
            if !head.starts_with(b"PK\x01\x02") {
                return None;
            }
            let name_len = usize::from(u16_at(head, 28));
            let name = self.prefix.get(at + 46..at + 46 + name_len)?;
            at += 46 + name_len + usize::from(u16_at(head, 30)) + usize::from(u16_at(head, 32));
            Some(Member {
                name,
                offset: u64::from(u32_at(head, 42)),
                compressed: u32_at(head, 20) as usize,
                size: u32_at(head, 24) as usize,
                flags: u16_at(head, 8),
                method: u16_at(head, 10),
            })
        })
    }

    pub(super) fn summary(&self) -> (usize, usize, std::collections::BTreeMap<String, usize>) {
        let mut types = std::collections::BTreeMap::new();
        let mut seen = 0;
        for member in self.members() {
            seen += 1;
            let leaf = member
                .name
                .rsplit(|byte| *byte == b'/')
                .next()
                .unwrap_or_default();
            if leaf.is_empty() {
                continue;
            }
            let extension = leaf
                .iter()
                .rposition(|byte| *byte == b'.')
                .map(|index| &leaf[index + 1..])
                .filter(|extension| {
                    (1..=12).contains(&extension.len())
                        && extension.iter().all(u8::is_ascii_alphanumeric)
                })
                .map(|extension| String::from_utf8_lossy(extension).to_ascii_lowercase())
                .unwrap_or_else(|| "other".to_owned());
            *types.entry(extension).or_default() += 1;
        }
        (self.total, seen, types)
    }

    pub(super) fn office_excerpt(
        &self,
        file: &mut File,
        suffix: &str,
        cancel: &AtomicBool,
        started: Instant,
    ) -> Result<Option<String>, DeviceError> {
        let paths: &[&[u8]] = match suffix {
            "docx" => &[b"word/document.xml"],
            "xlsx" => &[b"xl/sharedStrings.xml", b"xl/worksheets/sheet1.xml"],
            "pptx" => &[
                b"ppt/slides/slide1.xml",
                b"ppt/slides/slide2.xml",
                b"ppt/slides/slide3.xml",
            ],
            "odt" | "ods" | "odp" => &[b"content.xml"],
            _ => return Ok(None),
        };
        let mut text = String::new();
        for path in paths {
            read::check_analysis(cancel, started)?;
            let Some(member) = self.members().find(|member| member.name == *path) else {
                continue;
            };
            if member.flags & 1 != 0
                || member.size > MAX_XML
                || member.compressed > MAX_XML
                || member.offset + 30 > self.offset
            {
                continue;
            }
            let local = block(file, member.offset, 30)?;
            if !local.starts_with(b"PK\x03\x04")
                || u16_at(&local, 8) != member.method
                || u16_at(&local, 6) & 1 != 0
            {
                return Err(DeviceError::DecodeFailed);
            }
            let name_len = usize::from(u16_at(&local, 26));
            let start = member.offset + 30 + name_len as u64 + u64::from(u16_at(&local, 28));
            if start + member.compressed as u64 > self.offset
                || name_len != member.name.len()
                || block(file, member.offset + 30, name_len)? != member.name
            {
                return Err(DeviceError::DecodeFailed);
            }
            let compressed = block(file, start, member.compressed)?;
            let xml = match member.method {
                0 => compressed,
                8 => {
                    let mut data = Vec::new();
                    flate2::read::DeflateDecoder::new(compressed.as_slice())
                        .take(member.size as u64 + 1)
                        .read_to_end(&mut data)
                        .map_err(|_| DeviceError::DecodeFailed)?;
                    data
                }
                _ => continue,
            };
            if xml.len() != member.size {
                return Err(DeviceError::DecodeFailed);
            }
            let mut part = String::new();
            extract_xml(
                &xml,
                suffix,
                &mut part,
                (16 * 1024 - 128) / paths.len(),
                cancel,
                started,
            )?;
            if !part.is_empty() {
                if suffix == "xlsx" {
                    text.push_str(if *path == b"xl/sharedStrings.xml" {
                        "Shared strings sample:\n"
                    } else {
                        "First worksheet stored values (may include string indices):\n"
                    });
                }
                text.push_str(&part);
            }
        }
        Ok((!text.trim().is_empty()).then_some(text))
    }
}

fn extract_xml(
    xml: &[u8],
    suffix: &str,
    output: &mut String,
    limit: usize,
    cancel: &AtomicBool,
    started: Instant,
) -> Result<(), DeviceError> {
    use quick_xml::{Reader, XmlVersion, events::Event};
    let mut reader = Reader::from_reader(xml);
    let mut selected = false;
    loop {
        read::check_analysis(cancel, started)?;
        match reader.read_event().map_err(|_| DeviceError::DecodeFailed)? {
            Event::Start(tag) => {
                selected = match suffix {
                    "docx" | "pptx" => tag.local_name().as_ref() == "t",
                    "xlsx" => matches!(tag.local_name().as_ref(), "t" | "v"),
                    _ => matches!(tag.local_name().as_ref(), "p" | "span" | "h"),
                };
            }
            Event::End(_) => {
                if selected && !output.ends_with('\n') && output.len() < limit {
                    output.push('\n');
                }
                selected = false;
            }
            Event::GeneralRef(value) if selected && output.len() < limit - 4 => {
                if let Some(character) = value
                    .resolve_char_ref()
                    .map_err(|_| DeviceError::DecodeFailed)?
                {
                    if !character.is_control() {
                        output.push(character);
                    }
                } else if let Some(entity) =
                    quick_xml::escape::resolve_predefined_entity(value.as_ref())
                {
                    output.push_str(entity);
                }
            }
            Event::Text(text) if selected => {
                let text = text.xml_content(XmlVersion::Implicit1_0);
                let remaining = (limit - 1).saturating_sub(output.len());
                output.push_str(&text[..text.floor_char_boundary(remaining.min(text.len()))]);
                if output.len() >= limit - 1 {
                    break;
                }
            }
            Event::DocType(_) => return Err(DeviceError::UnsupportedResource),
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn fixture(name: &str, content: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(content).unwrap();
    let data = encoder.finish().unwrap();
    let mut local = vec![0; 30];
    local[..4].copy_from_slice(b"PK\x03\x04");
    local[8..10].copy_from_slice(&8_u16.to_le_bytes());
    local[18..22].copy_from_slice(&(data.len() as u32).to_le_bytes());
    local[22..26].copy_from_slice(&(content.len() as u32).to_le_bytes());
    local[26..28].copy_from_slice(&(name.len() as u16).to_le_bytes());
    local.extend_from_slice(name.as_bytes());
    local.extend_from_slice(&data);
    let offset = local.len();
    let mut central = vec![0; 46];
    central[..4].copy_from_slice(b"PK\x01\x02");
    central[10..12].copy_from_slice(&8_u16.to_le_bytes());
    central[20..24].copy_from_slice(&(data.len() as u32).to_le_bytes());
    central[24..28].copy_from_slice(&(content.len() as u32).to_le_bytes());
    central[28..30].copy_from_slice(&(name.len() as u16).to_le_bytes());
    central.extend_from_slice(name.as_bytes());
    let mut end = vec![0; 22];
    end[..4].copy_from_slice(b"PK\x05\x06");
    end[8..10].copy_from_slice(&1_u16.to_le_bytes());
    end[10..12].copy_from_slice(&1_u16.to_le_bytes());
    end[12..16].copy_from_slice(&(central.len() as u32).to_le_bytes());
    end[16..20].copy_from_slice(&(offset as u32).to_le_bytes());
    local.extend_from_slice(&central);
    local.extend_from_slice(&end);
    local
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_inspects_only_metadata_and_extracts_bounded_office_members() {
        let path = std::env::temp_dir().join(format!("movroot-archive-{}", uuid::Uuid::new_v4()));
        let data = fixture(
            "word/document.xml",
            b"<w:p><w:t>Invoice &amp; receipt</w:t></w:p>",
        );
        std::fs::write(&path, &data).unwrap();
        let mut file = File::open(&path).unwrap();
        let directory = Directory::read(&mut file, data.len() as u64).unwrap();
        let (count, inspected, extensions) = directory.summary();
        assert_eq!((count, inspected), (1, 1));
        assert_eq!(extensions["xml"], 1);
        let cancel = AtomicBool::new(false);
        assert_eq!(
            directory
                .office_excerpt(&mut file, "docx", &cancel, Instant::now())
                .unwrap()
                .as_deref(),
            Some("Invoice & receipt\n")
        );
        assert!(
            directory
                .office_excerpt(&mut file, "zip", &cancel, Instant::now())
                .unwrap()
                .is_none()
        );
        drop(file);
        let data = fixture("word/document.xml", &vec![b'x'; MAX_XML + 1]);
        std::fs::write(&path, &data).unwrap();
        let mut file = File::open(&path).unwrap();
        let directory = Directory::read(&mut file, data.len() as u64).unwrap();
        assert!(
            directory
                .office_excerpt(&mut file, "docx", &cancel, Instant::now())
                .unwrap()
                .is_none()
        );
        drop(file);
        std::fs::remove_file(path).unwrap();
    }
}
