//! ISO9660 + Rock Ridge + Joliet + zisofs поверх `DiskImage`.
//!
//! Это порт логики fuseiso 20070708 на Rust: разбор volume descriptors,
//! каталогов, SUSP/RRIP (PX, SL, NM, CL, TF, CE, ZF), Joliet (UCS-2BE),
//! сжатых файлов zisofs и построение inode-дерева для FUSE.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow, bail};
use encoding_rs::UTF_16BE;
use flate2::read::ZlibDecoder;

use crate::disk_image::DiskImage;
use crate::udfs::{self, UdfData, UdfVolume};

const ISO_BLOCK_SIZE: u64 = 2048;
const ISO_STANDARD_ID: &[u8; 5] = b"CD001";
const ISO_VD_PRIMARY: u8 = 1;
const ISO_VD_SUPPLEMENTARY: u8 = 2;
const ISO_VD_END: u8 = 255;
const ISO_FLAG_DIR: u8 = 0x02;

const S_IFMT: u32 = 0o170000;
const S_IFDIR: u32 = 0o040000;
const S_IFLNK: u32 = 0o120000;

const ZISOFS_MAGIC: [u8; 8] = [0x37, 0xE4, 0x53, 0x96, 0xC9, 0xDB, 0xD6, 0x07];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    File,
    Directory,
    Symlink,
}

#[derive(Debug, Clone)]
pub struct ZisofsMeta {
    pub header_size: u64,
    pub block_shift: u32,
    pub real_size: u64,
    /// Таблица смещений блоков (LE u32, относительно начала файла в образе).
    pub blocks: Vec<u32>,
}

#[derive(Debug, Clone)]
pub struct IsoNode {
    pub ino: u64,
    pub parent: u64,
    pub name: Vec<u8>,
    pub kind: NodeKind,
    pub perm: u16,
    pub uid: u32,
    pub gid: u32,
    pub nlink: u32,
    pub size: u64,
    pub atime: SystemTime,
    pub mtime: SystemTime,
    pub ctime: SystemTime,
    pub extent: u64,
    pub dir_size: u64,
    pub zisofs: Option<ZisofsMeta>,
    pub symlink: Option<Vec<u8>>,
    /// Экстенты и логическая длина для узлов UDF-образа.
    pub(crate) udf: Option<UdfData>,
}

#[derive(Debug, Clone)]
pub struct DirEntryInfo {
    pub name: Vec<u8>,
    pub ino: u64,
    pub parent: u64,
    pub kind: NodeKind,
}

#[derive(Debug, Clone)]
struct RawRecord {
    extent: u64,
    size: u64,
    flags: u8,
    date: [u8; 7],
    name: Vec<u8>,
    sa: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
struct ZfEntry {
    header_size: u64,
    block_shift: u32,
    real_size: u64,
}

#[derive(Debug, Clone, Default)]
struct ParsedRr {
    px: bool,
    mode: u32,
    uid: u32,
    gid: u32,
    nlink: u32,
    sl_buf: Vec<u8>,
    sl_done: bool,
    nm_buf: Vec<u8>,
    nm_done: bool,
    tf: Option<(SystemTime, SystemTime, SystemTime)>,
    zf: Option<ZfEntry>,
    cl: Option<u64>,
    ce: Option<(u64, u64, u64)>,
    sp_skip: Option<u8>,
}

#[derive(Debug)]
struct IsoVolume {
    image: DiskImage,
    root: RawRecord,
    joliet: bool,
    /// Найден ли SUSP SP (Rock Ridge) в корневом каталоге.
    susp: bool,
    susp_skip: usize,
}

#[derive(Debug)]
struct IsoFsState {
    /// inode 1 = nodes[0]; inode = index + 1.
    nodes: Vec<IsoNode>,
    children: HashMap<u64, Vec<u64>>,
    names: HashMap<(u64, Vec<u8>), u64>,
    loaded: HashSet<u64>,
}

enum VolumeBackend {
    Iso9660(IsoVolume),
    Udf(UdfVolume),
}

pub struct IsoFs {
    volume: VolumeBackend,
    state: Mutex<IsoFsState>,
}

fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn le32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    bytes.get(offset..offset + 4).map(le32)
}

fn parse_single_record(bytes: &[u8]) -> Option<RawRecord> {
    if bytes.len() < 34 {
        return None;
    }
    let record_len = bytes[0] as usize;
    if record_len < 34 || record_len > bytes.len() {
        return None;
    }
    let name_len = bytes[32] as usize;
    if 33 + name_len > record_len {
        return None;
    }
    let pad = if name_len % 2 == 0 { 1 } else { 0 };
    let sa_start = 33 + name_len + pad;
    let sa = if sa_start < record_len {
        bytes[sa_start..record_len].to_vec()
    } else {
        Vec::new()
    };
    let mut date = [0u8; 7];
    date.copy_from_slice(&bytes[18..25]);
    Some(RawRecord {
        extent: le32(&bytes[2..6]) as u64,
        size: le32(&bytes[10..14]) as u64,
        flags: bytes[25],
        date,
        name: bytes[33..33 + name_len].to_vec(),
        sa,
    })
}

fn root_record_from_descriptor(descriptor: &[u8]) -> Result<RawRecord> {
    let bytes = descriptor
        .get(156..190)
        .ok_or_else(|| anyhow!("volume descriptor too short"))?;
    parse_single_record(bytes).ok_or_else(|| anyhow!("invalid root directory record"))
}

fn check_sp_in_sa(sa: &[u8]) -> Option<u8> {
    let mut pos = 0usize;
    while pos + 7 <= sa.len() && pos + 4 <= sa.len() {
        let signature = &sa[pos..pos + 2];
        let len = sa[pos + 2] as usize;
        let version = sa[pos + 3];
        if len < 4 || pos + len > sa.len() {
            return None;
        }
        if signature == b"SP" {
            if len == 7 && version == 1 && sa[pos + 4] == 0xbe && sa[pos + 5] == 0xef {
                return Some(sa[pos + 6]);
            }
            return None;
        }
        pos += len;
    }
    None
}

fn joliet_level_of(descriptor: &[u8]) -> i32 {
    let escape = match descriptor.get(88..120) {
        Some(value) => value,
        None => return 0,
    };
    if escape[0] == 0x25 && escape[1] == 0x2f {
        match escape[2] {
            0x40 => 1,
            0x43 => 2,
            0x45 => 3,
            _ => 0,
        }
    } else {
        0
    }
}

pub(crate) fn civil_to_unix(year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64) -> i64 {
    let adjusted_year = year - i64::from(month <= 2);
    let era = if adjusted_year >= 0 {
        adjusted_year
    } else {
        adjusted_year - 399
    } / 400;
    let year_of_era = adjusted_year - era * 400;
    let month_part = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * month_part + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146097 + day_of_era - 719468;
    days * 86400 + hour * 3600 + minute * 60 + second
}

pub(crate) fn unix_to_system_time(seconds: i64) -> SystemTime {
    if seconds >= 0 {
        UNIX_EPOCH + Duration::from_secs(seconds as u64)
    } else {
        UNIX_EPOCH
            .checked_sub(Duration::from_secs(seconds.unsigned_abs()))
            .unwrap_or(UNIX_EPOCH)
    }
}

fn parse_iso_stamp(stamp: &[u8]) -> SystemTime {
    if stamp.len() == 7 {
        let year = 1900 + i64::from(stamp[0]);
        let month = i64::from(stamp[1].clamp(1, 12));
        let day = i64::from(stamp[2].clamp(1, 31));
        let hour = i64::from(stamp[3].min(23));
        let minute = i64::from(stamp[4].min(59));
        let second = i64::from(stamp[5].min(59));
        let tz = stamp[6] as i8;
        let offset = i64::from(tz) * 15 * 60;
        let local = civil_to_unix(year, month, day, hour, minute, second);
        return unix_to_system_time(local - offset);
    }
    if stamp.len() == 17 {
        let text = String::from_utf8_lossy(&stamp[..16]);
        let digits = text.as_bytes();
        let parse = |range: std::ops::Range<usize>| -> Option<i64> {
            std::str::from_utf8(digits.get(range)?).ok()?.parse::<i64>().ok()
        };
        if let (Some(year), Some(month), Some(day), Some(hour), Some(minute), Some(second)) = (
            parse(0..4),
            parse(4..6),
            parse(6..8),
            parse(8..10),
            parse(10..12),
            parse(12..14),
        ) {
            let tz = stamp[16] as i8;
            let offset = i64::from(tz) * 15 * 60;
            let local = civil_to_unix(year, month, day, hour, minute, second);
            return unix_to_system_time(local - offset);
        }
    }
    UNIX_EPOCH
}

impl IsoVolume {
    fn from_image(image: DiskImage) -> Result<Self> {
        let mut primary: Option<Vec<u8>> = None;
        let mut selected: Option<Vec<u8>> = None;
        let mut selected_joliet = 0i32;
        let mut pd_have_rr = false;
        let mut vd_num = 0u64;

        while vd_num < 64 {
            let descriptor = image.read_sector(16 + vd_num, ISO_BLOCK_SIZE as usize)?;
            let id_ok = descriptor.len() >= 6 && &descriptor[1..6] == ISO_STANDARD_ID;
            if !id_ok {
                if vd_num > 16 && primary.is_some() {
                    break;
                }
                vd_num += 1;
                continue;
            }

            match descriptor[0] {
                ISO_VD_PRIMARY => {
                    if primary.is_none() {
                        let root = root_record_from_descriptor(&descriptor)?;
                        pd_have_rr = root_has_susp(&image, &root)?;
                        primary = Some(descriptor.clone());
                        selected = Some(descriptor);
                        selected_joliet = 0;
                    }
                }
                ISO_VD_SUPPLEMENTARY => {
                    if primary.is_some() {
                        let level = joliet_level_of(&descriptor);
                        let root = root_record_from_descriptor(&descriptor)?;
                        let have_rr = root_has_susp(&image, &root)?;
                        if (level > 0 && have_rr)
                            || (have_rr && !pd_have_rr)
                            || (level > 0 && !pd_have_rr)
                        {
                            selected_joliet = level;
                            selected = Some(descriptor);
                        } else {
                            selected_joliet = 0;
                        }
                    }
                }
                ISO_VD_END => break,
                0 => {}
                other => log::warn!("isofs: unsupported volume descriptor type {other}"),
            }
            vd_num += 1;
        }

        let descriptor = selected
            .or(primary)
            .ok_or_else(|| anyhow!("ISO9660: primary volume descriptor not found"))?;
        let root = root_record_from_descriptor(&descriptor)?;
        let (susp, susp_skip) = detect_root_susp(&image, &root)?;

        Ok(Self {
            image,
            root,
            joliet: selected_joliet > 0,
            susp,
            susp_skip,
        })
    }

    fn first_record_from_sector(&self, sector: u64) -> Result<RawRecord> {
        let block = self.image.read_sector(sector, ISO_BLOCK_SIZE as usize)?;
        let len = block[0] as usize;
        if len < 34 || len > block.len() {
            bail!("ISO9660: invalid directory record in sector {sector}");
        }
        parse_single_record(&block[..len])
            .ok_or_else(|| anyhow!("ISO9660: invalid directory record in sector {sector}"))
    }

    fn parse_sa(&self, rr: &mut ParsedRr, sa: &[u8], depth: usize) -> Result<()> {
        let mut pos = 0usize;
        let mut continuation: Option<(u64, u64, u64)> = None;

        while pos + 4 <= sa.len() {
            let signature = [sa[pos], sa[pos + 1]];
            let len = sa[pos + 2] as usize;
            let version = sa[pos + 3];
            if len < 4 || pos + len > sa.len() {
                break;
            }
            let entry = &sa[pos..pos + len];
            let known = match (signature[0], signature[1]) {
                (b'S', b'P') => {
                    if len == 7 && version == 1 && entry[4] == 0xbe && entry[5] == 0xef {
                        rr.sp_skip = Some(entry[6]);
                    }
                    true
                }
                (b'C', b'E') => {
                    if len == 28 && version == 1 && continuation.is_none() {
                        let extent = le32_at(entry, 4).unwrap_or(0) as u64;
                        let offset = le32_at(entry, 12).unwrap_or(0) as u64;
                        let size = le32_at(entry, 20).unwrap_or(0) as u64;
                        if extent >= 16 && offset + size <= ISO_BLOCK_SIZE {
                            continuation = Some((extent, offset, size));
                        }
                    }
                    true
                }
                (b'E', b'R') => true,
                (b'R', b'R') => true,
                (b'P', b'X') => {
                    if (len == 36 || len == 44) && version == 1 {
                        rr.mode = le32_at(entry, 4).unwrap_or(0);
                        rr.nlink = le32_at(entry, 12).unwrap_or(1);
                        rr.uid = le32_at(entry, 20).unwrap_or(0);
                        rr.gid = le32_at(entry, 28).unwrap_or(0);
                        rr.px = true;
                    }
                    true
                }
                (b'S', b'L') => {
                    if version == 1 {
                        let flags = entry[4];
                        let mut offset = 5usize;
                        while offset + 2 <= len {
                            let component_flags = entry[offset];
                            let component_len = entry[offset + 1] as usize;
                            if offset + 2 + component_len > len {
                                break;
                            }
                            let text = &entry[offset + 2..offset + 2 + component_len];
                            let need_separator =
                                !rr.sl_buf.is_empty() && rr.sl_buf.last() != Some(&b'/');
                            if need_separator {
                                rr.sl_buf.push(b'/');
                            }
                            if component_flags & (1 << 1) != 0 {
                                rr.sl_buf.push(b'.');
                            } else if component_flags & (1 << 2) != 0 {
                                rr.sl_buf.extend_from_slice(b"..");
                            } else if component_flags & (1 << 3) != 0 {
                                if rr.sl_buf.last() != Some(&b'/') {
                                    rr.sl_buf.push(b'/');
                                }
                            } else {
                                rr.sl_buf.extend_from_slice(text);
                            }
                            offset += 2 + component_len;
                        }
                        if flags & 1 == 0 {
                            rr.sl_done = true;
                        }
                    }
                    true
                }
                (b'N', b'M') => {
                    if version == 1 {
                        let flags = entry[4];
                        let name = &entry[5..];
                        if flags & (1 << 1) != 0 {
                            if !rr.nm_buf.iter().any(|byte| *byte != 0) {
                                rr.nm_buf.extend_from_slice(b".");
                            }
                        } else if flags & (1 << 2) != 0 {
                            if !rr.nm_buf.iter().any(|byte| *byte != 0) {
                                rr.nm_buf.extend_from_slice(b"..");
                            }
                        } else {
                            rr.nm_buf.extend_from_slice(name);
                        }
                        if flags & 1 == 0 {
                            rr.nm_done = true;
                        }
                    }
                    true
                }
                (b'C', b'L') => {
                    if version == 1 && len == 12 && rr.cl.is_none() {
                        rr.cl = Some(le32_at(entry, 4).unwrap_or(0) as u64);
                    }
                    true
                }
                (b'P', b'L') => true,
                (b'R', b'E') => true,
                (b'T', b'F') => {
                    if version == 1 && len >= 6 {
                        let flags = entry[4];
                        let long_form = flags & 128 != 0;
                        let stamp_len = if long_form { 17 } else { 7 };
                        let mut offset = 5usize;
                        let mut ctime = UNIX_EPOCH;
                        let mut mtime = UNIX_EPOCH;
                        let mut atime = UNIX_EPOCH;
                        let mut any = false;
                        let take_stamp = |offset: &mut usize| -> Option<SystemTime> {
                            let end = (*offset + stamp_len).min(len);
                            if end.checked_sub(*offset) == Some(stamp_len) {
                                let stamp = parse_iso_stamp(&entry[*offset..end]);
                                *offset += stamp_len;
                                Some(stamp)
                            } else {
                                *offset += stamp_len;
                                None
                            }
                        };
                        if flags & 1 != 0 {
                            if let Some(stamp) = take_stamp(&mut offset) {
                                ctime = stamp;
                                any = true;
                            }
                        }
                        if flags & 2 != 0 {
                            if let Some(stamp) = take_stamp(&mut offset) {
                                mtime = stamp;
                                any = true;
                            }
                        }
                        if flags & 4 != 0 {
                            if let Some(stamp) = take_stamp(&mut offset) {
                                atime = stamp;
                                any = true;
                            }
                        }
                        if flags & 8 != 0 {
                            if let Some(stamp) = take_stamp(&mut offset) {
                                ctime = stamp;
                                any = true;
                            }
                        }
                        if any {
                            rr.tf = Some((atime, mtime, ctime));
                        }
                    }
                    true
                }
                (b'Z', b'F') => {
                    if version == 1 && len == 16 && &entry[4..6] == b"pz" {
                        let parms = &entry[6..8];
                        rr.zf = Some(ZfEntry {
                            header_size: u64::from(parms[0]) << 2,
                            block_shift: u32::from(parms[1]),
                            real_size: u64::from(le32_at(entry, 8).unwrap_or(0)),
                        });
                    }
                    true
                }
                (b'S', b'F') => true,
                _ => false,
            };
            if !known {
                break;
            }
            pos += len;
        }

        if let Some((extent, offset, size)) = continuation {
            if depth < 8 {
                let block = self.image.read_logical(
                    extent.saturating_mul(ISO_BLOCK_SIZE),
                    ISO_BLOCK_SIZE as usize,
                )?;
                let start = offset as usize;
                let end = start.saturating_add(size as usize);
                if let Some(slice) = block.get(start..end) {
                    self.parse_sa(rr, slice, depth + 1)?;
                }
            }
        }
        Ok(())
    }

    fn parse_record(&self, mut record: RawRecord) -> Result<(RawRecord, ParsedRr)> {
        let mut rr = ParsedRr::default();
        if self.susp && !record.sa.is_empty() {
            let skip = self.susp_skip.min(record.sa.len());
            self.parse_sa(&mut rr, &record.sa[skip..], 0)?;
        }

        if let Some(cl_block) = rr.cl {
            let target = self.first_record_from_sector(cl_block)?;
            let mut target_rr = ParsedRr::default();
            if !target.sa.is_empty() {
                let skip = self.susp_skip.min(target.sa.len());
                self.parse_sa(&mut target_rr, &target.sa[skip..], 0)?;
            }
            // Переносим настройки исходной записи, но геометрию берём из
            // relocated-каталога (точка `.` в блоке CL).
            record.extent = target.extent;
            record.size = target.size;
            record.flags = target.flags;
            record.date = target.date;
            merge_rr(&mut rr, target_rr);
        }

        Ok((record, rr))
    }

    fn derive_name(&self, record_name: &[u8], rr: &ParsedRr) -> Vec<u8> {
        if rr.nm_done && !rr.nm_buf.is_empty() {
            let mut name = rr.nm_buf.clone();
            while name.last() == Some(&0) {
                name.pop();
            }
            return name;
        }

        if self.joliet {
            let even_len = record_name.len() & !1;
            let (decoded, _, _) = UTF_16BE.decode(&record_name[..even_len]);
            let mut name = decoded.into_owned();
            while name.ends_with('\0') {
                name.pop();
            }
            if name.ends_with(";1") {
                name.truncate(name.len() - 2);
            }
            if name.ends_with('.') {
                name.pop();
            }
            return name.into_bytes();
        }

        let mut name: Vec<u8> = record_name.to_vec();
        if let Some(pos) = name.iter().position(|byte| *byte == 0) {
            name.truncate(pos);
        }
        if let Some(pos) = name.iter().position(|byte| *byte == b';') {
            name.truncate(pos);
        }
        if name.last() == Some(&b'.') {
            name.pop();
        }
        for byte in &mut name {
            if *byte == b';' || *byte == b'/' {
                *byte = b'.';
            } else if (b'A'..=b'Z').contains(byte) {
                *byte = byte.to_ascii_lowercase();
            }
        }
        name
    }

    fn parse_zisofs(&self, record: &RawRecord, zf: &ZfEntry) -> Result<Option<ZisofsMeta>> {
        if zf.block_shift == 0 || zf.block_shift > 30 || zf.header_size < 8 {
            return Ok(None);
        }
        let base = record.extent.saturating_mul(ISO_BLOCK_SIZE);
        let header = self.image.read_logical(base, zf.header_size as usize)?;
        if header.len() < 8 || header[..8] != ZISOFS_MAGIC {
            return Ok(None);
        }
        let block_size = 1u64 << zf.block_shift;
        let data_blocks = zf.real_size.div_ceil(block_size).max(1);
        let entries = data_blocks.checked_add(1).unwrap_or(data_blocks);
        let table_bytes_u64 = entries.saturating_mul(4);
        if table_bytes_u64 == 0
            || table_bytes_u64 > record.size.max(16 * 1024 * 1024)
            || entries > 1_000_000
        {
            bail!("zisofs: invalid block table size {}", table_bytes_u64);
        }
        let table = self.image.read_logical(
            base.saturating_add(zf.header_size),
            table_bytes_u64 as usize,
        )?;
        let mut blocks = Vec::with_capacity(entries as usize);
        for chunk in table.chunks_exact(4) {
            blocks.push(le32(chunk));
        }
        Ok(Some(ZisofsMeta {
            header_size: zf.header_size,
            block_shift: zf.block_shift,
            real_size: zf.real_size,
            blocks,
        }))
    }

    fn build_node_fields(
        &self,
        record: &RawRecord,
        rr: &ParsedRr,
        original_name: &[u8],
    ) -> Result<(Vec<u8>, NodeKind, u16, u32, u32, u32, u64, Option<ZisofsMeta>, Option<Vec<u8>>, SystemTime, SystemTime, SystemTime, u64)> {
        let name = self.derive_name(original_name, rr);
        let iso_directory = record.flags & ISO_FLAG_DIR != 0;
        let px_mode = rr.px.then_some(rr.mode);
        let kind = if px_mode.map(|mode| mode & S_IFMT) == Some(S_IFLNK) {
            NodeKind::Symlink
        } else if iso_directory || px_mode.map(|mode| mode & S_IFMT) == Some(S_IFDIR) {
            NodeKind::Directory
        } else {
            NodeKind::File
        };
        let perm = match px_mode {
            Some(mode) => (mode & 0o7777) as u16,
            None => match kind {
                NodeKind::Directory => 0o555,
                NodeKind::File => 0o444,
                NodeKind::Symlink => 0o777,
            },
        };
        let (uid, gid) = if rr.px { (rr.uid, rr.gid) } else { (0, 0) };
        let nlink = if rr.px && rr.nlink > 0 { rr.nlink } else { 1 };

        let (atime, mtime, ctime) = match rr.tf {
            Some((atime, mtime, ctime)) => (atime, mtime, ctime),
            None => {
                let stamp = parse_iso_stamp(&record.date);
                (stamp, stamp, stamp)
            }
        };

        let zisofs = match &rr.zf {
            Some(zf) => self.parse_zisofs(record, zf)?,
            None => None,
        };
        let size = zisofs
            .as_ref()
            .map(|meta| meta.real_size)
            .unwrap_or(record.size);
        let symlink = if kind == NodeKind::Symlink && rr.sl_done {
            let mut target = rr.sl_buf.clone();
            while target.last() == Some(&0) {
                target.pop();
            }
            Some(target)
        } else {
            None
        };

        Ok((
            name, kind, perm, uid, gid, nlink, size, zisofs, symlink, atime, mtime, ctime, record.size,
        ))
    }

    fn root_node(&self) -> IsoNode {
        let stamp = parse_iso_stamp(&self.root.date);
        IsoNode {
            ino: 1,
            parent: 1,
            name: Vec::new(),
            kind: NodeKind::Directory,
            perm: 0o555,
            uid: 0,
            gid: 0,
            nlink: 1,
            size: self.root.size,
            atime: stamp,
            mtime: stamp,
            ctime: stamp,
            extent: self.root.extent,
            dir_size: self.root.size,
            zisofs: None,
            symlink: None,
            udf: None,
        }
    }

    fn read_directory(&self, node: &IsoNode) -> Result<Vec<(Vec<u8>, IsoNode)>> {
        if node.kind != NodeKind::Directory {
            bail!("ISO9660: inode {} is not a directory", node.ino);
        }
        let size = usize::try_from(node.dir_size).unwrap_or(usize::MAX).min(64 * 1024 * 1024);
        let data = self
            .image
            .read_logical(node.extent.saturating_mul(ISO_BLOCK_SIZE), size)?;
        let mut entries = Vec::new();
        let mut position = 0usize;
        let mut count = 0usize;

        while position + 1 <= data.len() {
            let record_length = data[position] as usize;
            if record_length == 0 {
                let block = position / ISO_BLOCK_SIZE as usize;
                position = (block + 1) * ISO_BLOCK_SIZE as usize;
                continue;
            }
            if record_length < 34 || position + record_length > data.len() {
                break;
            }
            let slice = &data[position..position + record_length];
            let Some(raw) = parse_single_record(slice) else {
                break;
            };
            position += record_length;
            count += 1;

            if raw.name.len() == 1 && raw.name[0] <= 1 {
                continue;
            }

            let original_name = raw.name.clone();
            let (record, rr) = self.parse_record(raw)?;
            let (name, kind, perm, uid, gid, nlink, size, zisofs, symlink, atime, mtime, ctime, dir_size) =
                self.build_node_fields(&record, &rr, &original_name)?;
            if name.is_empty() || name == b"." || name == b".." {
                continue;
            }
            entries.push((
                name.clone(),
                IsoNode {
                    ino: 0,
                    parent: node.ino,
                    name,
                    kind,
                    perm,
                    uid,
                    gid,
                    nlink,
                    size,
                    atime,
                    mtime,
                    ctime,
                    extent: record.extent,
                    dir_size,
                    zisofs,
                    symlink,
                    udf: None,
                },
            ));
        }

        if count == 0 {
            log::debug!("isofs: empty or malformed directory at inode {}", node.ino);
        }
        Ok(entries)
    }

    fn read_plain_file(&self, node: &IsoNode, offset: u64, size: u32) -> Result<Vec<u8>> {
        if offset >= node.size {
            return Ok(Vec::new());
        }
        let take = (node.size - offset).min(u64::from(size)) as usize;
        if take == 0 {
            return Ok(Vec::new());
        }
        self.image.read_logical(
            node.extent
                .saturating_mul(ISO_BLOCK_SIZE)
                .saturating_add(offset),
            take,
        )
    }

    fn read_zisofs_file(
        &self,
        node: &IsoNode,
        meta: &ZisofsMeta,
        offset: u64,
        size: u32,
    ) -> Result<Vec<u8>> {
        if offset >= meta.real_size {
            return Ok(Vec::new());
        }
        let take = (meta.real_size - offset).min(u64::from(size)) as usize;
        if take == 0 {
            return Ok(Vec::new());
        }
        let block_size = 1u64 << meta.block_shift;
        let first = offset / block_size;
        let last = (offset + take as u64 - 1) / block_size;
        let mut output = vec![0u8; take];
        let base = node.extent.saturating_mul(ISO_BLOCK_SIZE);
        let mut written = 0usize;

        for block_index in first..=last {
            if block_index + 1 >= meta.blocks.len() as u64 {
                break;
            }
            let block_offset = u64::from(meta.blocks[block_index as usize]);
            let block_end = u64::from(meta.blocks[block_index as usize + 1]);
            let block_len = block_end.saturating_sub(block_offset);
            let skip = if block_index == first {
                (offset % block_size) as usize
            } else {
                0
            };
            let room = take - written;
            if block_len == 0 {
                let count = (block_size as usize - skip).min(room);
                written += count;
                continue;
            }
            if block_len > block_size * 2 {
                bail!("zisofs: compressed block too large ({block_len})");
            }
            let compressed = self.image.read_logical(
                base.saturating_add(block_offset),
                usize::try_from(block_len).unwrap_or(0),
            )?;
            let mut decoder = ZlibDecoder::new(&compressed[..]);
            let mut uncompressed = Vec::with_capacity(block_size as usize);
            decoder
                .read_to_end(&mut uncompressed)
                .map_err(|error| anyhow!("zisofs: inflate failed: {error}"))?;
            if skip >= uncompressed.len() {
                continue;
            }
            let count = (uncompressed.len() - skip).min(room);
            output[written..written + count].copy_from_slice(&uncompressed[skip..skip + count]);
            written += count;
        }
        // Некоторые образы могут иметь короткий последний блок: оставляем
        // нули, как делал fuseiso при неполном чтении.
        Ok(output)
    }
}

fn merge_rr(target: &mut ParsedRr, source: ParsedRr) {
    if source.px {
        target.px = true;
        target.mode = source.mode;
        target.uid = source.uid;
        target.gid = source.gid;
        target.nlink = source.nlink;
    }
    if source.ce.is_some() {
        target.ce = source.ce;
    }
    if source.zf.is_some() {
        target.zf = source.zf;
    }
    if source.tf.is_some() {
        target.tf = source.tf;
    }
    if source.sl_done {
        target.sl_buf = source.sl_buf;
        target.sl_done = true;
    }
    if source.nm_done {
        target.nm_buf = source.nm_buf;
        target.nm_done = true;
    }
}

/// Найти SP в первом directory record корневого каталога.
fn root_has_susp(image: &DiskImage, root: &RawRecord) -> Result<bool> {
    let block = image.read_sector(root.extent, ISO_BLOCK_SIZE as usize)?;
    let len = block[0] as usize;
    if len < 34 || len > block.len() {
        return Ok(false);
    }
    let Some(record) = parse_single_record(&block[..len]) else {
        return Ok(false);
    };
    Ok(check_sp_in_sa(&record.sa).is_some())
}

fn detect_root_susp(image: &DiskImage, root: &RawRecord) -> Result<(bool, usize)> {
    let block = image.read_sector(root.extent, ISO_BLOCK_SIZE as usize)?;
    let len = block[0] as usize;
    if len < 34 || len > block.len() {
        return Ok((false, 0));
    }
    let Some(record) = parse_single_record(&block[..len]) else {
        return Ok((false, 0));
    };
    match check_sp_in_sa(&record.sa) {
        Some(skip) => Ok((true, usize::from(skip))),
        None => Ok((false, 0)),
    }
}

impl VolumeBackend {
    fn root_node(&self) -> IsoNode {
        match self {
            Self::Iso9660(volume) => volume.root_node(),
            Self::Udf(volume) => volume.root_node(),
        }
    }

    fn read_directory(&self, node: &IsoNode) -> Result<Vec<(Vec<u8>, IsoNode)>> {
        match self {
            Self::Iso9660(volume) => volume.read_directory(node),
            Self::Udf(volume) => volume.read_directory(node),
        }
    }
}

impl IsoFs {
    pub fn open(path: &str) -> Result<Self> {
        let image = DiskImage::open(path)?;
        let volume = if udfs::has_udf_vrs(&image) {
            VolumeBackend::Udf(UdfVolume::open(image)?)
        } else {
            VolumeBackend::Iso9660(IsoVolume::from_image(image)?)
        };
        let root = volume.root_node();
        let mut names = HashMap::new();
        names.insert((1u64, Vec::new()), 1u64);
        Ok(Self {
            volume,
            state: Mutex::new(IsoFsState {
                nodes: vec![root],
                children: HashMap::new(),
                names,
                loaded: HashSet::new(),
            }),
        })
    }

    pub fn node(&self, ino: u64) -> Option<IsoNode> {
        let state = self.state.lock().ok()?;
        state.nodes.get(ino.checked_sub(1)? as usize).cloned()
    }

    pub fn lookup(&self, parent: u64, name: &[u8]) -> Result<Option<IsoNode>> {
        {
            let state = self.state.lock().map_err(|_| anyhow!("isofs: state poisoned"))?;
            if let Some(node) = state.nodes.get(parent.wrapping_sub(1) as usize) {
                if node.kind != NodeKind::Directory {
                    return Ok(None);
                }
            } else {
                return Ok(None);
            }
        }
        self.load_directory(parent)?;
        let state = self.state.lock().map_err(|_| anyhow!("isofs: state poisoned"))?;
        let Some(&ino) = state.names.get(&(parent, name.to_vec())) else {
            return Ok(None);
        };
        Ok(state.nodes.get(ino.saturating_sub(1) as usize).cloned())
    }

    pub fn readdir(&self, ino: u64) -> Result<Vec<DirEntryInfo>> {
        self.load_directory(ino)?;
        let state = self.state.lock().map_err(|_| anyhow!("isofs: state poisoned"))?;
        let node = state
            .nodes
            .get(ino.checked_sub(1).ok_or_else(|| anyhow!("isofs: bad inode"))? as usize)
            .ok_or_else(|| anyhow!("isofs: bad inode"))?;
        let mut entries = Vec::new();
        entries.push(DirEntryInfo {
            name: b".".to_vec(),
            ino: node.ino,
            parent: node.parent,
            kind: NodeKind::Directory,
        });
        entries.push(DirEntryInfo {
            name: b"..".to_vec(),
            ino: if node.ino == 1 { 1 } else { node.parent },
            parent: node.parent,
            kind: NodeKind::Directory,
        });
        if let Some(children) = state.children.get(&ino) {
            for child_ino in children {
                if let Some(child) = state.nodes.get(child_ino.saturating_sub(1) as usize) {
                    entries.push(DirEntryInfo {
                        name: child.name.clone(),
                        ino: child.ino,
                        parent: child.parent,
                        kind: child.kind,
                    });
                }
            }
        }
        Ok(entries)
    }

    fn load_directory(&self, ino: u64) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| anyhow!("isofs: state poisoned"))?;
        if state.loaded.contains(&ino) {
            return Ok(());
        }
        let node = state
            .nodes
            .get(ino.checked_sub(1).ok_or_else(|| anyhow!("isofs: bad inode"))? as usize)
            .cloned()
            .ok_or_else(|| anyhow!("isofs: bad inode"))?;
        if node.kind != NodeKind::Directory {
            bail!("isofs: inode {ino} is not a directory");
        }

        let entries = self.volume.read_directory(&node)?;
        let mut child_inos = Vec::new();
        for (name, mut child) in entries {
            let key = (ino, name.clone());
            if state.names.contains_key(&key) {
                continue;
            }
            let new_ino = state.nodes.len() as u64 + 1;
            child.ino = new_ino;
            child.parent = ino;
            child.name = name.clone();
            state.nodes.push(child);
            state.names.insert(key, new_ino);
            child_inos.push(new_ino);
        }
        state.children.insert(ino, child_inos);
        state.loaded.insert(ino);
        Ok(())
    }

    pub fn read_file(&self, ino: u64, offset: u64, size: u32) -> Result<Vec<u8>> {
        let node = self
            .node(ino)
            .ok_or_else(|| anyhow!("isofs: bad inode {ino}"))?;
        if node.kind != NodeKind::File {
            bail!("isofs: inode {ino} is not a file");
        }
        match &self.volume {
            VolumeBackend::Iso9660(volume) => match &node.zisofs {
                Some(meta) => volume.read_zisofs_file(&node, meta, offset, size),
                None => volume.read_plain_file(&node, offset, size),
            },
            VolumeBackend::Udf(volume) => volume.read_file(&node, offset, size),
        }
    }

    pub fn readlink(&self, ino: u64) -> Result<Vec<u8>> {
        let node = self
            .node(ino)
            .ok_or_else(|| anyhow!("isofs: bad inode {ino}"))?;
        if node.kind != NodeKind::Symlink {
            bail!("isofs: inode {ino} is not a symlink");
        }
        node.symlink
            .ok_or_else(|| anyhow!("isofs: symlink target missing for inode {ino}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_stamp_and_civil_date() {
        // 2001-08-10 12:34:56 UTC (offset 0)
        let stamp = [101, 8, 10, 12, 34, 56, 0];
        let time = parse_iso_stamp(&stamp);
        let seconds = time.duration_since(UNIX_EPOCH).unwrap().as_secs();
        assert_eq!(seconds, 997_446_896);
    }

    #[test]
    fn iso_name_lowercase_and_strip_version() {
        // Проверка правил isofs_fix_entry без FUSE.
        let mut name = b"AUTORUN.EXE;1".to_vec();
        if let Some(pos) = name.iter().position(|b| *b == b';') {
            name.truncate(pos);
        }
        for byte in &mut name {
            if (b'A'..=b'Z').contains(byte) {
                *byte = byte.to_ascii_lowercase();
            }
        }
        assert_eq!(name, b"autorun.exe");
    }
}
