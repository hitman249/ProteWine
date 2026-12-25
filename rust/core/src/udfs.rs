//! Чтение UDF-образов (OSTA UDF / ECMA-167) поверх `DiskImage`.
//!
//! Поддерживается базовая однопартиционная схема UDF 1.02/1.50/2.01:
//! AVDP -> Volume Descriptor Sequence (PD/LVD) -> File Set Descriptor ->
//! File Entry/Extended File Entry -> Allocation Descriptors (short/long/
//! extended/In-ICB) и каталоги File Identifier Descriptor с именами OSTA
//! Compressed Unicode. Type 2 partition maps (UDF 2.50 metadata/VAT) не
//! поддерживаются: такие образы отклоняются явной ошибкой.

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};

use crate::disk_image::{
    DiskImage, UdfVsdKind, UDF_VSD_MAX_SECTORS, UDF_VSD_START, udf_vsd_kind,
};
use crate::isofs::{IsoNode, NodeKind, civil_to_unix, unix_to_system_time};

const UDF_BLOCK_SIZE: u64 = 2048;
const UDF_BLOCK_USIZE: usize = 2048;
const VDS_MAX_BLOCKS: u64 = 256;
const MAX_EXTENT_CHAIN: usize = 64;
const MAX_DIRECTORY_BYTES: usize = 64 * 1024 * 1024;
const MAX_SYMLINK_BYTES: u64 = 64 * 1024;

const TAG_AVDP: u16 = 2;
const TAG_VDP: u16 = 3;
const TAG_PD: u16 = 5;
const TAG_LVD: u16 = 6;
const TAG_TD: u16 = 8;
const TAG_FSD: u16 = 0x0100;
const TAG_FID: u16 = 0x0101;
const TAG_AED: u16 = 0x0102;
const TAG_FE: u16 = 0x0105;
const TAG_EFE: u16 = 0x010A;

const FID_FIXED_SIZE: usize = 38;
const FID_NAME_ALIGN: usize = 4;
const FID_CHAR_DELETED: u8 = 0x04;
const FID_CHAR_PARENT: u8 = 0x08;
const FID_CHAR_METADATA: u8 = 0x10;
const FID_SKIP_MASK: u8 = FID_CHAR_DELETED | FID_CHAR_PARENT | FID_CHAR_METADATA;

const FE_HEADER_SIZE: usize = 176;
const EFE_HEADER_SIZE: usize = 216;
const AED_HEADER_SIZE: usize = 24;

const EXT_TYPE_MASK: u32 = 0xC000_0000;
const EXT_LENGTH_MASK: u32 = 0x3FFF_FFFF;
const EXT_TYPE_RECORDED: u32 = 0x0000_0000;
const EXT_TYPE_ZERO_ALLOCATED: u32 = 0x4000_0000;
const EXT_TYPE_ZERO_UNALLOCATED: u32 = 0x8000_0000;
const EXT_TYPE_NEXT: u32 = 0xC000_0000;

const ICB_FILE_TYPE_DIRECTORY: u8 = 4;
const ICB_FILE_TYPE_SYMLINK: u8 = 12;
const ICB_AD_MASK: u16 = 0x0007;
const ICB_AD_SHORT: u8 = 0;
const ICB_AD_LONG: u8 = 1;
const ICB_AD_EXTENDED: u8 = 2;
const ICB_AD_IN_ICB: u8 = 3;

const PERM_O_EXEC: u32 = 0x0001;
const PERM_O_WRITE: u32 = 0x0002;
const PERM_O_READ: u32 = 0x0004;
const PERM_G_EXEC: u32 = 0x0020;
const PERM_G_WRITE: u32 = 0x0040;
const PERM_G_READ: u32 = 0x0080;
const PERM_U_EXEC: u32 = 0x0400;
const PERM_U_WRITE: u32 = 0x0800;
const PERM_U_READ: u32 = 0x1000;

const PATH_ROOT: u8 = 1;
const PATH_PARENT: u8 = 3;
const PATH_CURRENT: u8 = 4;
const PATH_NAME: u8 = 5;

#[derive(Debug, Clone)]
pub(crate) struct UdfExtent {
    /// Байтовое смещение записанных данных в образе (0 для sparse).
    offset: u64,
    /// Логическая длина экстента в байтах.
    length: u64,
    /// Экстент не записан на носителе: чтение возвращает нули.
    zero: bool,
}

impl UdfExtent {
    fn recorded(offset: u64, length: u64) -> Self {
        Self { offset, length, zero: false }
    }

    fn zeros(length: u64) -> Self {
        Self { offset: 0, length, zero: true }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct UdfData {
    extents: Vec<UdfExtent>,
    info_len: u64,
}

#[derive(Debug, Clone)]
struct Partition {
    number: u16,
    start: u64,
    length: u64,
}

/// Раздел, уже разрешённый по номеру partition reference из long_ad.
#[derive(Debug, Clone, Copy)]
struct PartitionRef {
    start: u64,
    length: u64,
}

#[derive(Debug, Clone, Copy)]
struct DescriptorRef {
    block: u32,
    part_ref: u16,
}

#[derive(Debug)]
pub(crate) struct UdfVolume {
    image: DiskImage,
    partitions: Vec<PartitionRef>,
    root: IsoNode,
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    bytes
        .get(offset..offset + 2)
        .and_then(|slice| slice.try_into().ok())
        .map(u16::from_le_bytes)
        .unwrap_or(0)
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    bytes
        .get(offset..offset + 4)
        .and_then(|slice| slice.try_into().ok())
        .map(u32::from_le_bytes)
        .unwrap_or(0)
}

fn u64_at(bytes: &[u8], offset: usize) -> u64 {
    bytes
        .get(offset..offset + 8)
        .and_then(|slice| slice.try_into().ok())
        .map(u64::from_le_bytes)
        .unwrap_or(0)
}

fn tag_id(block: &[u8]) -> u16 {
    u16_at(block, 0)
}

fn parse_long_ad_ref(bytes: &[u8], offset: usize) -> DescriptorRef {
    DescriptorRef { block: u32_at(bytes, offset + 4), part_ref: u16_at(bytes, offset + 8) }
}

/// Проверка Volume Recognition Sequence (BEA01/NSR02|NSR03/TEA01) в
/// логических секторах 16+. Используется при выборе UDF-ветки разбора.
pub(crate) fn has_udf_vrs(image: &DiskImage) -> bool {
    let mut saw_bea = false;
    let mut saw_nsr = false;

    for index in 0..UDF_VSD_MAX_SECTORS {
        let Ok(block) = image.read_sector(UDF_VSD_START + u64::from(index), 16) else {
            break;
        };
        match udf_vsd_kind(&block) {
            UdfVsdKind::Beginning => {
                if saw_bea {
                    break;
                }
                saw_bea = true;
            }
            UdfVsdKind::Nsr => {
                if !saw_bea {
                    break;
                }
                saw_nsr = true;
            }
            UdfVsdKind::Terminating => return saw_bea && saw_nsr,
            UdfVsdKind::Other => {
                if !saw_bea {
                    break;
                }
            }
            UdfVsdKind::Unknown => break,
        }
    }
    false
}

fn parse_timestamp(block: &[u8], offset: usize) -> SystemTime {
    let Some(stamp) = block.get(offset..offset + 12) else {
        return UNIX_EPOCH;
    };
    let year = i64::from(u16_at(stamp, 2));
    if year == 0 {
        return UNIX_EPOCH;
    }
    let month = i64::from(stamp[4].clamp(1, 12));
    let day = i64::from(stamp[5].clamp(1, 31));
    let hour = i64::from(stamp[6].min(23));
    let minute = i64::from(stamp[7].min(59));
    let second = i64::from(stamp[8].min(59));
    let type_and_tz = u16_at(stamp, 0);
    let raw_tz = (type_and_tz & 0x0fff) as i16;
    let tz_minutes = if raw_tz & 0x0800 != 0 {
        i64::from(raw_tz - 0x1000)
    } else {
        i64::from(raw_tz)
    };
    let local = civil_to_unix(year, month, day, hour, minute, second);
    // Для локального/согласованного времени часовой пояс задан в минутах
    // со знаком; CUT (тип 0) хранит уже UTC.
    let utc = if type_and_tz & 0xf000 == 0 {
        local
    } else {
        local - tz_minutes * 60
    };
    unix_to_system_time(utc)
}

fn map_id(id: u32) -> u32 {
    if id == u32::MAX { 0 } else { id }
}

fn class_bits(permissions: u32, read: u32, write: u32, exec: u32) -> u16 {
    let mut bits = 0u16;
    if permissions & read != 0 {
        bits |= 4;
    }
    if permissions & write != 0 {
        bits |= 2;
    }
    if permissions & exec != 0 {
        bits |= 1;
    }
    bits
}

/// Биты ECMA-167 permissions (other/group/owner) в Unix-режим.
fn unix_permissions(permissions: u32, kind: NodeKind) -> u16 {
    let other = class_bits(permissions, PERM_O_READ, PERM_O_WRITE, PERM_O_EXEC);
    let group = class_bits(permissions, PERM_G_READ, PERM_G_WRITE, PERM_G_EXEC) << 3;
    let owner = class_bits(permissions, PERM_U_READ, PERM_U_WRITE, PERM_U_EXEC) << 6;
    let mode = other | group | owner;
    if mode != 0 {
        return mode;
    }
    match kind {
        NodeKind::Directory => 0o555,
        NodeKind::Symlink => 0o777,
        NodeKind::File => 0o444,
    }
}

/// Декодирование OSTA Compressed Unicode (CS0) из File Identifier.
fn decode_cs0_name(raw: &[u8]) -> Option<Vec<u8>> {
    let (&compression, body) = raw.split_first()?;
    let text = match compression {
        8 => body.iter().map(|byte| char::from(*byte)).collect::<String>(),
        16 => {
            if body.len() % 2 != 0 {
                return None;
            }
            let units: Vec<u16> = body
                .chunks_exact(2)
                .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                .collect();
            String::from_utf16_lossy(&units)
        }
        _ => return None,
    };
    let trimmed = text.trim_end_matches('\0');
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return None;
    }
    let sanitized = trimmed.replace('/', "_");
    Some(sanitized.into_bytes())
}

fn resolve_block(partitions: &[PartitionRef], part_ref: u16, lbn: u32) -> Result<u64> {
    let partition = partitions
        .get(part_ref as usize)
        .ok_or_else(|| anyhow!("UDF: partition reference {part_ref} out of range"))?;
    let offset = u64::from(lbn);
    if offset >= partition.length {
        bail!("UDF: logical block {lbn} outside partition {part_ref}");
    }
    partition
        .start
        .checked_add(offset)
        .ok_or_else(|| anyhow!("UDF: block address overflow"))
}

fn read_partition_block(
    image: &DiskImage,
    partitions: &[PartitionRef],
    part_ref: u16,
    lbn: u32,
) -> Result<Vec<u8>> {
    let sector = resolve_block(partitions, part_ref, lbn)?;
    image.read_sector(sector, UDF_BLOCK_USIZE)
}

fn find_anchor_block(image: &DiskImage) -> Result<u64> {
    let total = image.logical_sector_count();
    let mut candidates = vec![256u64, total.saturating_sub(256), total.saturating_sub(1)];
    candidates.sort_unstable();
    candidates.dedup();

    for candidate in candidates {
        let block = image.read_sector(candidate, UDF_BLOCK_USIZE)?;
        if tag_id(&block) == TAG_AVDP {
            return Ok(candidate);
        }
    }
    bail!("UDF: anchor volume descriptor pointer not found")
}

/// Пройти Volume Descriptor Sequence по AVDP, включая переходы через VDP.
fn collect_vds(image: &DiskImage, location: u64, length: u64) -> Result<Vec<Vec<u8>>> {
    let mut blocks: Vec<Vec<u8>> = Vec::new();
    let mut extent = (location, length);
    let mut visited: Vec<u64> = Vec::new();

    for _ in 0..8 {
        let (loc, len) = extent;
        let count = (len / UDF_BLOCK_SIZE).min(VDS_MAX_BLOCKS);
        if count == 0 {
            break;
        }
        let mut next: Option<(u64, u64)> = None;
        let mut terminated = false;

        for index in 0..count {
            let sector = loc.saturating_add(index);
            if visited.contains(&sector) {
                break;
            }
            visited.push(sector);
            let block = image.read_sector(sector, UDF_BLOCK_USIZE)?;
            let tag = tag_id(&block);
            if tag == TAG_TD {
                terminated = true;
                break;
            }
            if tag == 0 {
                break;
            }
            if tag == TAG_VDP {
                let next_len = u64::from(u32_at(&block, 20));
                let next_loc = u64::from(u32_at(&block, 24));
                next = Some((next_loc, next_len));
                break;
            }
            blocks.push(block);
        }

        if terminated {
            break;
        }
        let Some((next_loc, next_len)) = next else {
            break;
        };
        extent = (next_loc, next_len);
    }

    if blocks.is_empty() {
        bail!("UDF: volume descriptor sequence is empty");
    }
    Ok(blocks)
}

fn parse_partitions(descriptors: &[Vec<u8>]) -> Result<Vec<Partition>> {
    let mut partitions = Vec::new();
    for block in descriptors {
        if tag_id(block) != TAG_PD {
            continue;
        }
        partitions.push(Partition {
            number: u16_at(block, 22),
            start: u64::from(u32_at(block, 188)),
            length: u64::from(u32_at(block, 192)),
        });
    }
    if partitions.is_empty() {
        bail!("UDF: partition descriptor not found");
    }
    Ok(partitions)
}

fn parse_lvd(
    lvd: &[u8],
    partitions: &[Partition],
) -> Result<(DescriptorRef, Vec<PartitionRef>)> {
    let block_size = u64::from(u32_at(lvd, 212));
    if block_size != UDF_BLOCK_SIZE {
        bail!("UDF: unsupported logical block size {block_size}");
    }
    let fsd_ref = parse_long_ad_ref(lvd, 248);
    let map_len = u32_at(lvd, 264) as usize;
    let num_maps = u32_at(lvd, 268) as usize;
    let maps = lvd
        .get(440..440 + map_len)
        .ok_or_else(|| anyhow!("UDF: partition map table exceeds logical volume descriptor"))?;

    let mut refs = Vec::new();
    let mut position = 0usize;
    for _ in 0..num_maps {
        let Some(map_type) = maps.get(position).copied() else {
            bail!("UDF: truncated partition map");
        };
        let entry_len = maps
            .get(position + 1)
            .copied()
            .ok_or_else(|| anyhow!("UDF: truncated partition map"))? as usize;
        if entry_len < 2 || position + entry_len > maps.len() {
            bail!("UDF: malformed partition map");
        }
        if map_type != 1 {
            bail!("UDF: unsupported partition map type {map_type}");
        }
        if entry_len < 6 {
            bail!("UDF: malformed type 1 partition map");
        }
        let partition_number = u16_at(maps, position + 4);
        let partition = partitions
            .iter()
            .find(|partition| partition.number == partition_number)
            .ok_or_else(|| anyhow!("UDF: partition {partition_number} descriptor missing"))?;
        refs.push(PartitionRef { start: partition.start, length: partition.length });
        position += entry_len;
    }
    if refs.is_empty() {
        bail!("UDF: logical volume has no partition maps");
    }
    Ok((fsd_ref, refs))
}

#[derive(Debug, Clone)]
struct FeFields {
    kind: NodeKind,
    ad_type: u8,
    uid: u32,
    gid: u32,
    permissions: u32,
    nlink: u32,
    info_len: u64,
    atime: SystemTime,
    mtime: SystemTime,
    ctime: SystemTime,
    header_size: usize,
    eattr_len: usize,
    ad_len: usize,
}

fn parse_fe_fields(block: &[u8], tag: u16) -> Result<FeFields> {
    let file_type = *block
        .get(27)
        .ok_or_else(|| anyhow!("UDF: truncated ICB descriptor"))?;
    let flags = u16_at(block, 34);
    let ad_type = (flags & ICB_AD_MASK) as u8;
    let kind = match file_type {
        ICB_FILE_TYPE_DIRECTORY => NodeKind::Directory,
        ICB_FILE_TYPE_SYMLINK => NodeKind::Symlink,
        _ => NodeKind::File,
    };

    let (mut info_len, atime_off, mtime_off, ctime_off, header_size, eattr_off, ad_off) =
        match tag {
            TAG_FE => (u64_at(block, 56), 72, 84, 96, FE_HEADER_SIZE, 168, 172),
            TAG_EFE => (u64_at(block, 56), 80, 92, 104, EFE_HEADER_SIZE, 208, 212),
            other => bail!("UDF: unsupported ICB descriptor tag {other:#06x}"),
        };
    if tag == TAG_EFE && info_len == 0 {
        info_len = u64_at(block, 64);
    }

    let eattr_len = u32_at(block, eattr_off) as usize;
    let ad_len = u32_at(block, ad_off) as usize;
    let header_end = header_size
        .checked_add(eattr_len)
        .and_then(|value| value.checked_add(ad_len))
        .ok_or_else(|| anyhow!("UDF: descriptor length overflow"))?;
    if header_end > block.len() {
        bail!("UDF: descriptor lengths {header_end} exceed block");
    }

    Ok(FeFields {
        kind,
        ad_type,
        uid: map_id(u32_at(block, 36)),
        gid: map_id(u32_at(block, 40)),
        permissions: u32_at(block, 44),
        nlink: u32::from(u16_at(block, 48)).max(1),
        info_len,
        atime: parse_timestamp(block, atime_off),
        mtime: parse_timestamp(block, mtime_off),
        ctime: parse_timestamp(block, ctime_off),
        header_size,
        eattr_len,
        ad_len,
    })
}

#[derive(Debug, Clone, Copy)]
enum AdType {
    Short,
    Long,
    Extended,
}

impl AdType {
    fn from_flag(value: u8) -> Result<Self> {
        match value {
            ICB_AD_SHORT => Ok(Self::Short),
            ICB_AD_LONG => Ok(Self::Long),
            ICB_AD_EXTENDED => Ok(Self::Extended),
            other => bail!("UDF: unsupported allocation descriptor type {other}"),
        }
    }

    fn entry_size(self) -> usize {
        match self {
            Self::Short => 8,
            Self::Long => 16,
            Self::Extended => 20,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ParsedAd {
    kind: u32,
    logical_len: u64,
    recorded_len: u64,
    block: u32,
    part_ref: u16,
}

fn parse_ad_entry(ad_type: AdType, entry: &[u8], current_part: u16) -> ParsedAd {
    match ad_type {
        AdType::Short => {
            let raw = u32_at(entry, 0);
            let kind = raw & EXT_TYPE_MASK;
            let length = u64::from(raw & EXT_LENGTH_MASK);
            ParsedAd {
                kind,
                logical_len: length,
                recorded_len: if kind == EXT_TYPE_RECORDED { length } else { 0 },
                block: u32_at(entry, 4),
                part_ref: current_part,
            }
        }
        AdType::Long => {
            let raw = u32_at(entry, 0);
            let kind = raw & EXT_TYPE_MASK;
            let length = u64::from(raw & EXT_LENGTH_MASK);
            ParsedAd {
                kind,
                logical_len: length,
                recorded_len: if kind == EXT_TYPE_RECORDED { length } else { 0 },
                block: u32_at(entry, 4),
                part_ref: u16_at(entry, 8),
            }
        }
        AdType::Extended => {
            let raw = u32_at(entry, 0);
            let kind = raw & EXT_TYPE_MASK;
            let recorded = u64::from(u32_at(entry, 4));
            let information = u64::from(u32_at(entry, 8));
            let logical_len = if information != 0 {
                information
            } else {
                u64::from(raw & EXT_LENGTH_MASK)
            };
            ParsedAd {
                kind,
                logical_len,
                recorded_len: if kind == EXT_TYPE_RECORDED {
                    recorded.min(logical_len)
                } else {
                    0
                },
                block: u32_at(entry, 12),
                part_ref: u16_at(entry, 16),
            }
        }
    }
}

fn validate_extent_bounds(
    partitions: &[PartitionRef],
    part_ref: u16,
    block: u32,
    length: u64,
) -> Result<()> {
    let partition = partitions
        .get(part_ref as usize)
        .ok_or_else(|| anyhow!("UDF: partition reference {part_ref} out of range"))?;
    let blocks = length.div_ceil(UDF_BLOCK_SIZE);
    let end = u64::from(block)
        .checked_add(blocks)
        .ok_or_else(|| anyhow!("UDF: extent block overflow"))?;
    if end > partition.length {
        bail!("UDF: extent exceeds partition {part_ref}");
    }
    Ok(())
}

fn append_extent(
    partitions: &[PartitionRef],
    extents: &mut Vec<UdfExtent>,
    parsed: &ParsedAd,
    info_len: u64,
    total: &mut u64,
) -> Result<()> {
    if *total >= info_len {
        return Ok(());
    }
    let remaining = info_len - *total;
    match parsed.kind {
        EXT_TYPE_RECORDED => {
            let recorded = parsed.recorded_len.min(remaining);
            if recorded > 0 {
                validate_extent_bounds(partitions, parsed.part_ref, parsed.block, recorded)?;
                let sector = resolve_block(partitions, parsed.part_ref, parsed.block)?;
                let offset = sector
                    .checked_mul(UDF_BLOCK_SIZE)
                    .ok_or_else(|| anyhow!("UDF: extent offset overflow"))?;
                extents.push(UdfExtent::recorded(offset, recorded));
                *total += recorded;
            }
            let zero_len = parsed
                .logical_len
                .saturating_sub(parsed.recorded_len)
                .min(info_len - *total);
            if zero_len > 0 {
                extents.push(UdfExtent::zeros(zero_len));
                *total += zero_len;
            }
        }
        EXT_TYPE_ZERO_ALLOCATED | EXT_TYPE_ZERO_UNALLOCATED => {
            let length = parsed.logical_len.min(remaining);
            if length > 0 {
                extents.push(UdfExtent::zeros(length));
                *total += length;
            }
        }
        other => bail!("UDF: unknown extent type {other:#010x}"),
    }
    Ok(())
}

fn collect_extents(
    image: &DiskImage,
    partitions: &[PartitionRef],
    ad_type: AdType,
    initial: &[u8],
    fe_part_ref: u16,
    info_len: u64,
) -> Result<Vec<UdfExtent>> {
    if info_len == 0 {
        return Ok(Vec::new());
    }
    let entry_size = ad_type.entry_size();
    let mut current = initial.to_vec();
    let mut current_part = fe_part_ref;
    let mut position = 0usize;
    let mut visited: Vec<u64> = Vec::new();
    let mut chains = 0usize;
    let mut extents = Vec::new();
    let mut total = 0u64;

    loop {
        if total >= info_len || position + entry_size > current.len() {
            break;
        }
        let entry = &current[position..position + entry_size];
        position += entry_size;
        let parsed = parse_ad_entry(ad_type, entry, current_part);

        if parsed.kind == EXT_TYPE_NEXT {
            chains += 1;
            if chains > MAX_EXTENT_CHAIN {
                bail!("UDF: allocation descriptor chain too long");
            }
            let sector = resolve_block(partitions, parsed.part_ref, parsed.block)?;
            if visited.contains(&sector) {
                bail!("UDF: allocation descriptor chain cycle");
            }
            visited.push(sector);
            let aed = image.read_sector(sector, UDF_BLOCK_USIZE)?;
            if tag_id(&aed) != TAG_AED {
                bail!("UDF: allocation extent descriptor expected at block {}", parsed.block);
            }
            let descriptors_len = u32_at(&aed, 20) as usize;
            let Some(descriptors) = aed.get(AED_HEADER_SIZE..AED_HEADER_SIZE + descriptors_len)
            else {
                bail!("UDF: allocation extent descriptor length exceeds block");
            };
            current = descriptors.to_vec();
            current_part = parsed.part_ref;
            position = 0;
            continue;
        }

        append_extent(partitions, &mut extents, &parsed, info_len, &mut total)?;
    }
    Ok(extents)
}

fn read_udf_data(image: &DiskImage, data: &UdfData, offset: u64, size: usize) -> Result<Vec<u8>> {
    let start = offset.min(data.info_len);
    let end = start.saturating_add(size as u64).min(data.info_len);
    if end <= start {
        return Ok(Vec::new());
    }
    let take = (end - start) as usize;
    let mut output = vec![0u8; take];
    let mut logical = 0u64;

    for extent in &data.extents {
        let extent_end = logical.saturating_add(extent.length);
        if extent_end <= start {
            logical = extent_end;
            continue;
        }
        if logical >= end {
            break;
        }
        if !extent.zero {
            let overlap_start = start.max(logical);
            let overlap_end = end.min(extent_end);
            if overlap_end > overlap_start {
                let dest = (overlap_start - start) as usize;
                let count = (overlap_end - overlap_start) as usize;
                let source = extent.offset.saturating_add(overlap_start - logical);
                let bytes = image.read_logical(source, count)?;
                output[dest..dest + count].copy_from_slice(bytes.get(..count).unwrap_or(&[]));
            }
        }
        logical = extent_end;
    }
    Ok(output)
}

fn push_string_component(target: &mut String, component: &str) {
    if !target.is_empty() && !target.ends_with('/') {
        target.push('/');
    }
    target.push_str(component);
}

/// Цель UDF-симлинка: последовательность pathComponent (ECMA-167 4/14.16).
fn parse_udf_symlink(bytes: &[u8]) -> Vec<u8> {
    let mut target = String::new();
    let mut position = 0usize;
    while position + 4 <= bytes.len() {
        let component_type = bytes[position];
        let length = bytes[position + 1] as usize;
        let start = position + 4;
        let end = start + length;
        if end > bytes.len() {
            break;
        }
        let data = &bytes[start..end];
        match component_type {
            PATH_ROOT => target.push('/'),
            PATH_PARENT => push_string_component(&mut target, ".."),
            PATH_CURRENT => push_string_component(&mut target, "."),
            PATH_NAME => {
                if let Some(name) = decode_cs0_name(data) {
                    push_string_component(&mut target, &String::from_utf8_lossy(&name));
                }
            }
            _ => {}
        }
        position = end;
    }
    target.into_bytes()
}

fn build_icb_data(
    image: &DiskImage,
    partitions: &[PartitionRef],
    block: &[u8],
    fields: &FeFields,
    ad_start: usize,
    fe_sector: u64,
    fe_part_ref: u16,
) -> Result<(UdfData, Option<Vec<u8>>)> {
    let extents = if fields.info_len == 0 {
        Vec::new()
    } else if fields.ad_type == ICB_AD_IN_ICB {
        let available = block.len().saturating_sub(ad_start);
        let length = fields.info_len.min(available as u64);
        if length == 0 {
            Vec::new()
        } else {
            let offset = fe_sector
                .checked_mul(UDF_BLOCK_SIZE)
                .and_then(|value| value.checked_add(ad_start as u64))
                .ok_or_else(|| anyhow!("UDF: in-ICB data offset overflow"))?;
            vec![UdfExtent::recorded(offset, length)]
        }
    } else {
        let ad_type = AdType::from_flag(fields.ad_type)?;
        let ad_end = ad_start + fields.ad_len;
        let ads = block
            .get(ad_start..ad_end)
            .ok_or_else(|| anyhow!("UDF: allocation descriptors exceed block"))?;
        collect_extents(image, partitions, ad_type, ads, fe_part_ref, fields.info_len)?
    };

    let data = UdfData { extents, info_len: fields.info_len };
    let symlink = if fields.kind == NodeKind::Symlink && fields.info_len > 0 {
        if fields.info_len > MAX_SYMLINK_BYTES {
            None
        } else {
            let bytes = read_udf_data(image, &data, 0, fields.info_len as usize)?;
            Some(parse_udf_symlink(&bytes))
        }
    } else {
        None
    };
    Ok((data, symlink))
}

fn parse_icb(
    image: &DiskImage,
    partitions: &[PartitionRef],
    reference: DescriptorRef,
) -> Result<IsoNode> {
    let fe_sector = resolve_block(partitions, reference.part_ref, reference.block)?;
    let block = image.read_sector(fe_sector, UDF_BLOCK_USIZE)?;
    let tag = tag_id(&block);
    let fields = parse_fe_fields(&block, tag)?;
    let perm = unix_permissions(fields.permissions, fields.kind);
    let ad_start = fields.header_size + fields.eattr_len;
    let (data, symlink) = build_icb_data(
        image,
        partitions,
        &block,
        &fields,
        ad_start,
        fe_sector,
        reference.part_ref,
    )?;

    Ok(IsoNode {
        ino: 0,
        parent: 0,
        name: Vec::new(),
        kind: fields.kind,
        perm,
        uid: fields.uid,
        gid: fields.gid,
        nlink: fields.nlink,
        size: fields.info_len,
        atime: fields.atime,
        mtime: fields.mtime,
        ctime: fields.ctime,
        extent: 0,
        dir_size: fields.info_len,
        zisofs: None,
        symlink,
        udf: Some(data),
    })
}

struct FidEntry {
    name: Vec<u8>,
    icb: DescriptorRef,
}

enum FidParse {
    Entry(FidEntry, usize),
    Skip(usize),
}

fn parse_fid_at(block: &[u8], position: usize) -> Option<FidParse> {
    if position + FID_FIXED_SIZE > block.len() || u16_at(block, position) != TAG_FID {
        return None;
    }
    let characteristics = block[position + 18];
    let file_ident_len = block[position + 19] as usize;
    let imp_use_len = u16_at(block, position + 36) as usize;
    let total = (FID_FIXED_SIZE + imp_use_len + file_ident_len + FID_NAME_ALIGN - 1)
        & !(FID_NAME_ALIGN - 1);
    if total < FID_FIXED_SIZE || position + total > block.len() {
        return None;
    }
    let name_start = position + FID_FIXED_SIZE + imp_use_len;
    let name_end = name_start + file_ident_len;
    if name_end > position + total {
        return None;
    }
    if characteristics & FID_SKIP_MASK != 0 || file_ident_len == 0 {
        return Some(FidParse::Skip(total));
    }
    let Some(name) = decode_cs0_name(&block[name_start..name_end]) else {
        log::warn!("udf: unsupported filename encoding in directory block");
        return Some(FidParse::Skip(total));
    };
    let icb = DescriptorRef {
        block: u32_at(block, position + 24),
        part_ref: u16_at(block, position + 28),
    };
    Some(FidParse::Entry(FidEntry { name, icb }, total))
}

fn parse_fid_block(
    image: &DiskImage,
    partitions: &[PartitionRef],
    block: &[u8],
    entries: &mut Vec<(Vec<u8>, IsoNode)>,
) -> Result<()> {
    let mut position = 0usize;
    while let Some(parsed) = parse_fid_at(block, position) {
        let (entry, advance) = match parsed {
            FidParse::Skip(advance) => {
                position += advance;
                continue;
            }
            FidParse::Entry(entry, advance) => (entry, advance),
        };
        let mut child = parse_icb(image, partitions, entry.icb)?;
        child.name = entry.name.clone();
        entries.push((entry.name, child));
        position += advance;
    }
    Ok(())
}

fn read_directory_entries(
    image: &DiskImage,
    partitions: &[PartitionRef],
    node: &IsoNode,
) -> Result<Vec<(Vec<u8>, IsoNode)>> {
    if node.kind != NodeKind::Directory {
        bail!("UDF: inode {} is not a directory", node.ino);
    }
    let data = node
        .udf
        .as_ref()
        .ok_or_else(|| anyhow!("UDF: directory has no data"))?;
    let size = usize::try_from(data.info_len)
        .unwrap_or(usize::MAX)
        .min(MAX_DIRECTORY_BYTES);
    let bytes = read_udf_data(image, data, 0, size)?;
    let mut entries = Vec::new();
    for block_start in (0..bytes.len()).step_by(UDF_BLOCK_USIZE) {
        let block_end = (block_start + UDF_BLOCK_USIZE).min(bytes.len());
        parse_fid_block(image, partitions, &bytes[block_start..block_end], &mut entries)?;
    }
    Ok(entries)
}

impl UdfVolume {
    pub(crate) fn open(image: DiskImage) -> Result<Self> {
        let anchor = find_anchor_block(&image)?;
        let anchor_block = image
            .read_sector(anchor, UDF_BLOCK_USIZE)
            .with_context(|| format!("UDF: read anchor block {anchor}"))?;
        let main_len = u64::from(u32_at(&anchor_block, 16));
        let main_loc = u64::from(u32_at(&anchor_block, 20));
        let descriptors = collect_vds(&image, main_loc, main_len)?;
        let partitions = parse_partitions(&descriptors)?;
        let lvd = descriptors
            .iter()
            .find(|block| tag_id(block) == TAG_LVD)
            .ok_or_else(|| anyhow!("UDF: logical volume descriptor not found"))?;
        let (fsd_ref, partition_refs) = parse_lvd(lvd, &partitions)?;

        let fsd_block = read_partition_block(&image, &partition_refs, fsd_ref.part_ref, fsd_ref.block)?;
        if tag_id(&fsd_block) != TAG_FSD {
            bail!("UDF: file set descriptor not found at block {}", fsd_ref.block);
        }
        let root_ref = parse_long_ad_ref(&fsd_block, 400);
        let mut root = parse_icb(&image, &partition_refs, root_ref)?;
        if root.kind != NodeKind::Directory {
            bail!("UDF: root ICB is not a directory");
        }
        root.ino = 1;
        root.parent = 1;
        root.name = Vec::new();

        Ok(Self { image, partitions: partition_refs, root })
    }

    pub(crate) fn root_node(&self) -> IsoNode {
        self.root.clone()
    }

    pub(crate) fn read_directory(&self, node: &IsoNode) -> Result<Vec<(Vec<u8>, IsoNode)>> {
        read_directory_entries(&self.image, &self.partitions, node)
    }

    pub(crate) fn read_file(&self, node: &IsoNode, offset: u64, size: u32) -> Result<Vec<u8>> {
        if node.kind != NodeKind::File {
            bail!("UDF: inode {} is not a file", node.ino);
        }
        if offset >= node.size {
            return Ok(Vec::new());
        }
        let data = node
            .udf
            .as_ref()
            .ok_or_else(|| anyhow!("UDF: file has no data"))?;
        let take = (node.size - offset).min(u64::from(size)) as usize;
        read_udf_data(&self.image, data, offset, take)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_bytes(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn cs0_utf16_name_decodes() {
        let raw = hex_bytes("10041f044004380432043504420020043c04380440002e007400780074");
        let name = decode_cs0_name(&raw).unwrap();
        assert_eq!(String::from_utf8(name).unwrap(), "Привет мир.txt");
    }

    #[test]
    fn cs0_comp8_maps_low_byte_and_sanitizes_slash() {
        let name = decode_cs0_name(&[8, b'A', 0x80, b'/', b'B']).unwrap();
        assert_eq!(name, "A\u{80}_B".as_bytes());
        assert_eq!(decode_cs0_name(&[8]), None);
        assert_eq!(decode_cs0_name(&[8, b'.']), None);
        assert_eq!(decode_cs0_name(&[7, b'A']), None);
        assert_eq!(decode_cs0_name(&[16, 0x00]), None);
    }

    #[test]
    fn permissions_convert_ecma_bits_to_unix_mode() {
        // 0x14a5 = owner r-x, group r-x, other r-x (как в mkisofs UDF).
        assert_eq!(unix_permissions(0x14a5, NodeKind::Directory), 0o555);
        assert_eq!(unix_permissions(0x0000, NodeKind::File), 0o444);
        assert_eq!(unix_permissions(0x0000, NodeKind::Directory), 0o555);
        assert_eq!(unix_permissions(0x0000, NodeKind::Symlink), 0o777);
        assert_eq!(unix_permissions(0x1884, NodeKind::File), 0o644);
    }

    #[test]
    fn timestamp_parses_cut_and_local_timezone() {
        let mut cut = [0u8; 12];
        cut[0..2].copy_from_slice(&0u16.to_le_bytes());
        cut[2..4].copy_from_slice(&2015u16.to_le_bytes());
        cut[4..9].copy_from_slice(&[9, 15, 6, 23, 58]);
        let expected = civil_to_unix(2015, 9, 15, 6, 23, 58);
        assert_eq!(parse_timestamp(&cut, 0), unix_to_system_time(expected));

        let mut local = cut;
        local[0..2].copy_from_slice(&0x1078_u16.to_le_bytes());
        assert_eq!(parse_timestamp(&local, 0), unix_to_system_time(expected - 120 * 60));
        assert_eq!(parse_timestamp(&local, 10), UNIX_EPOCH);
    }

    #[test]
    fn allocation_descriptors_parse_extents() {
        // short_ad: записано 288 байт в блок 3.
        let short = hex_bytes("2001000003000000");
        let parsed = parse_ad_entry(AdType::Short, &short, 7);
        assert_eq!(parsed.kind, EXT_TYPE_RECORDED);
        assert_eq!(parsed.logical_len, 288);
        assert_eq!(parsed.recorded_len, 288);
        assert_eq!(parsed.block, 3);
        assert_eq!(parsed.part_ref, 7);

        // long_ad: непрочитанный выделенный экстент на разделе 2.
        let mut long = [0u8; 16];
        long[0..4].copy_from_slice(&0x4000_0100_u32.to_le_bytes());
        long[4..8].copy_from_slice(&42_u32.to_le_bytes());
        long[8..10].copy_from_slice(&2_u16.to_le_bytes());
        let parsed = parse_ad_entry(AdType::Long, &long, 0);
        assert_eq!(parsed.kind, EXT_TYPE_ZERO_ALLOCATED);
        assert_eq!(parsed.logical_len, 256);
        assert_eq!(parsed.recorded_len, 0);
        assert_eq!(parsed.block, 42);
        assert_eq!(parsed.part_ref, 2);

        // ext_ad: записано 100 из 200 логических байт, блок 9.
        let mut extended = [0u8; 20];
        extended[0..4].copy_from_slice(&100_u32.to_le_bytes());
        extended[4..8].copy_from_slice(&100_u32.to_le_bytes());
        extended[8..12].copy_from_slice(&200_u32.to_le_bytes());
        extended[12..16].copy_from_slice(&9_u32.to_le_bytes());
        extended[16..18].copy_from_slice(&1_u16.to_le_bytes());
        let parsed = parse_ad_entry(AdType::Extended, &extended, 0);
        assert_eq!(parsed.kind, EXT_TYPE_RECORDED);
        assert_eq!(parsed.logical_len, 200);
        assert_eq!(parsed.recorded_len, 100);
        assert_eq!(parsed.block, 9);
        assert_eq!(parsed.part_ref, 1);
    }

    #[test]
    fn symlink_path_components_build_target() {
        let mut bytes = Vec::new();
        push_path_component(&mut bytes, PATH_ROOT, &[]);
        push_path_component(&mut bytes, PATH_NAME, &[8, b'a', b'.', b't', b'x', b't']);
        push_path_component(&mut bytes, PATH_PARENT, &[]);
        push_path_component(&mut bytes, PATH_CURRENT, &[]);
        assert_eq!(parse_udf_symlink(&bytes), b"/a.txt/../.".to_vec());
    }

    fn push_path_component(bytes: &mut Vec<u8>, component_type: u8, data: &[u8]) {
        bytes.push(component_type);
        bytes.push(data.len() as u8);
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(data);
    }

    #[test]
    fn fid_block_skips_parent_and_deleted_entries() {
        let mut block = vec![0u8; 2048];
        // Валидный FID для "a" (compID 8 + 'a' = 2 байта).
        let fid_len = (FID_FIXED_SIZE + 2 + 3) & !3;
        block[0..2].copy_from_slice(&TAG_FID.to_le_bytes());
        block[18] = 0;
        block[19] = 2;
        block[24..28].copy_from_slice(&6u32.to_le_bytes());
        block[28..30].copy_from_slice(&0u16.to_le_bytes());
        block[38] = 8;
        block[39] = b'a';
        let parsed = parse_fid_at(&block, 0).expect("fid parsed");
        let FidParse::Entry(entry, advance) = parsed else {
            panic!("expected entry");
        };
        assert_eq!(entry.name, b"a");
        assert_eq!(advance, fid_len);
        assert_eq!(entry.icb.block, 6);
        assert_eq!(entry.icb.part_ref, 0);

        // Тот же FID с PARENT-битом должен быть пропущен.
        block[18] = FID_CHAR_PARENT;
        let parsed = parse_fid_at(&block, 0).expect("fid parsed");
        let FidParse::Skip(advance) = parsed else {
            panic!("expected skip");
        };
        assert_eq!(advance, fid_len);
        assert!(parse_fid_at(&block, fid_len).is_none());
    }
}

