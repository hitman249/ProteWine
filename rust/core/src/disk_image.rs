//! Чтение секторов CD/DVD-образов разных форматов.
//!
//! Образы не распаковываются: логические 2048-байтовые блоки ISO9660
//! читаются по смещениям в исходном файле. Поддерживаются:
//! - `.iso` — плоский ISO9660 (2048 байт/сектор);
//! - `.img` (CloneCD) / `.mdf` (Alcohol) / `.bin` — raw CD-сектора 2352,
//!   2336 или 2448 байт (MDF с 96-байтовым subchannel);
//! - `.nrg` (Nero) — ISO со смещением 150 секторов (307200 байт);
//! - `.cue` — описание дорожек BIN образа (берётся первая data-дорожка).

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};

/// Геометрия образа: образец raw-сектора и начало логического нулевого сектора.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SectorLayout {
    /// Байт на физический сектор файла (2048, 2336, 2352, 2448).
    pub stride: u64,
    /// Смещение пользовательских данных внутри raw-сектора.
    pub data_offset: u64,
    /// Смещение начала образа в файле (NRG, дорожка CUE).
    pub base_offset: u64,
}

impl SectorLayout {
    pub fn file_offset(&self, sector: u64) -> Option<u64> {
        let sector_offset = sector.checked_mul(self.stride)?;
        self.base_offset
            .checked_add(sector_offset)?
            .checked_add(self.data_offset)
    }
}

/// Открытый образ и его геометрия.
#[derive(Debug)]
pub struct DiskImage {
    file: File,
    len: u64,
    pub layout: SectorLayout,
    pub format: &'static str,
}

impl DiskImage {
    pub fn open(path: &str) -> Result<Self> {
        let path = Path::new(path);
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        if extension == "cue" {
            return Self::open_cue(path);
        }

        let file = File::open(path).with_context(|| format!("open image {}", path.display()))?;
        let len = file.metadata()?.len();
        let layout = detect_layout(&file, len)
            .with_context(|| format!("unsupported disk image {}", path.display()))?;
        let format = format_name(&layout);
        Ok(Self { file, len, layout, format })
    }

    fn open_cue(path: &Path) -> Result<Self> {
        let base_dir = path.parent().unwrap_or(Path::new("."));
        let tracks = parse_cue(path)?;
        let mut errors: Vec<String> = Vec::new();

        for track in &tracks {
            let image_path = base_dir.join(&track.file);
            let file = match File::open(&image_path) {
                Ok(file) => file,
                Err(error) => {
                    errors.push(format!("{}: {error}", image_path.display()));
                    continue;
                }
            };
            let len = file.metadata()?.len();
            let Some((stride, data_offset)) = mode_layout(&track.mode) else {
                continue;
            };
            let base_offset = track.start_frames.checked_mul(stride).unwrap_or(0);
            for offset in data_offsets_for_stride(stride, data_offset) {
                let layout = SectorLayout { stride, data_offset: offset, base_offset };
                if has_valid_descriptors(&file, len, &layout) {
                    let format = format_name(&layout);
                    return Ok(Self { file, len, layout, format });
                }
            }
            if base_offset == 0 {
                if let Ok(auto) = detect_layout(&file, len) {
                    let format = format_name(&auto);
                    return Ok(Self { file, len, layout: auto, format });
                }
            }
        }

        let details = if errors.is_empty() { String::new() } else { format!(" ({})", errors.join("; ")) };
        bail!("CUE {}: подходящая data-дорожка с ISO9660/UDF не найдена{details}", path.display())
    }

    /// Количество логических секторов образа (данные без pregap/заголовков).
    pub fn logical_sector_count(&self) -> u64 {
        let payload = self.len.saturating_sub(self.layout.base_offset);
        let stride = self.layout.stride;
        if stride == 0 { 0 } else { payload / stride }
    }

    /// Прочитать пользовательские данные сектора `sector` как блок 2048 байт.
    /// Хвост за пределами файла заполняется нулями.
    pub fn read_sector(&self, sector: u64, size: usize) -> Result<Vec<u8>> {
        let offset = self
            .layout
            .file_offset(sector)
            .ok_or_else(|| anyhow!("sector {sector} overflow"))?;
        let mut buffer = vec![0u8; size];
        if offset >= self.len {
            return Ok(buffer);
        }
        let available = ((self.len - offset) as usize).min(size);
        read_exact_at(&self.file, &mut buffer[..available], offset)?;
        Ok(buffer)
    }

    /// Прочитать логические байты ISO9660 (блоки по 2048 байт), без учёта
    /// raw-заголовков секторов. Данные за EOF считаются нулями.
    pub fn read_logical(&self, logical_offset: u64, len: usize) -> Result<Vec<u8>> {
        const LOGICAL_BLOCK: u64 = 2048;
        let mut output = vec![0u8; len];
        let mut done = 0usize;

        while done < len {
            let position = logical_offset + done as u64;
            let sector = position / LOGICAL_BLOCK;
            let in_block = (position % LOGICAL_BLOCK) as usize;
            let take = (len - done).min(LOGICAL_BLOCK as usize - in_block);
            let offset = self
                .layout
                .file_offset(sector)
                .and_then(|value| value.checked_add(in_block as u64))
                .ok_or_else(|| anyhow!("logical offset {position} overflow"))?;
            if offset < self.len {
                let available = ((self.len - offset) as usize).min(take);
                read_exact_at(&self.file, &mut output[done..done + available], offset)?;
            }
            done += take;
        }

        Ok(output)
    }
}

fn read_exact_at(file: &File, mut buffer: &mut [u8], mut offset: u64) -> Result<()> {
    while !buffer.is_empty() {
        let read = file.read_at(buffer, offset)?;
        if read == 0 {
            break;
        }
        offset += read as u64;
        let remaining = buffer.len() - read;
        buffer = &mut buffer[read..];
        if remaining == 0 {
            break;
        }
    }
    Ok(())
}

fn format_name(layout: &SectorLayout) -> &'static str {
    match (layout.stride, layout.data_offset) {
        (2048, 0) if layout.base_offset > 0 => "NRG",
        (2048, 0) => "ISO9660",
        (2352, 16) => "MODE1/2352",
        (2352, 24) => "MODE2/2352",
        (2352, 0) => "MODE2/2352 RAW",
        (2336, 16) | (2336, 8) => "MODE2/2336",
        (2448, 16) => "MDF MODE1/2448",
        (2448, 24) => "MDF MODE2/2448",
        _ => "disk image",
    }
}

/// Первый сектор Volume Recognition Sequence (общий для CD001 и UDF).
pub(crate) const UDF_VSD_START: u64 = 16;
/// Максимум секторов, просматриваемых в Volume Recognition Sequence.
pub(crate) const UDF_VSD_MAX_SECTORS: u64 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UdfVsdKind {
    Beginning,
    Nsr,
    Terminating,
    Other,
    Unknown,
}

/// Классифицировать Volume Structure Descriptor по первым байтам сектора.
pub(crate) fn udf_vsd_kind(block: &[u8]) -> UdfVsdKind {
    let Some(header) = block.get(0..7) else {
        return UdfVsdKind::Unknown;
    };
    if header[0] != 0 || header[6] != 1 {
        return UdfVsdKind::Unknown;
    }
    match &header[1..6] {
        b"BEA01" => UdfVsdKind::Beginning,
        b"NSR02" | b"NSR03" => UdfVsdKind::Nsr,
        b"TEA01" => UdfVsdKind::Terminating,
        b"BOOT2" | b"CD001" | b"CDW02" => UdfVsdKind::Other,
        _ => UdfVsdKind::Unknown,
    }
}

/// Проверить не только CD001 в 16-м секторе, но и всю цепочку volume
/// descriptors до терминатора (тип 255). Это отсекает ложные совпадения
/// при восстановлении base_offset с неверным шагом сектора.
fn has_iso9660_descriptors(file: &File, len: u64, layout: &SectorLayout) -> bool {
    let mut saw_end = false;
    for index in 16u64..64 {
        let Some(offset) = layout.file_offset(index) else {
            return false;
        };
        if offset + 6 > len {
            return false;
        }
        let mut buffer = [0u8; 6];
        if file.read_exact_at(&mut buffer, offset).is_err() {
            return false;
        }
        if &buffer[1..6] != b"CD001" {
            return false;
        }
        if buffer[0] == 255 {
            saw_end = true;
            break;
        }
        if !matches!(buffer[0], 0 | 1 | 2 | 3) {
            return false;
        }
    }
    saw_end
}

/// Volume Recognition Sequence чистого UDF-образа: BEA01, NSR02/NSR03,
/// TEA01 (без ISO9660-бриджа CD001).
fn has_udf_descriptors(file: &File, len: u64, layout: &SectorLayout) -> bool {
    let mut saw_bea = false;
    let mut saw_nsr = false;
    for index in UDF_VSD_START..UDF_VSD_START + UDF_VSD_MAX_SECTORS {
        let Some(offset) = layout.file_offset(index) else {
            return false;
        };
        if offset + 8 > len {
            return false;
        }
        let mut buffer = [0u8; 8];
        if file.read_exact_at(&mut buffer, offset).is_err() {
            return false;
        }
        match udf_vsd_kind(&buffer) {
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

fn has_valid_descriptors(file: &File, len: u64, layout: &SectorLayout) -> bool {
    has_iso9660_descriptors(file, len, layout) || has_udf_descriptors(file, len, layout)
}

fn candidate_layouts() -> Vec<SectorLayout> {
    vec![
        // ISO / NRG
        SectorLayout { stride: 2048, data_offset: 0, base_offset: 0 },
        SectorLayout { stride: 2048, data_offset: 0, base_offset: 307200 },
        // raw CD: Mode 1 и Mode 2 Form 1
        SectorLayout { stride: 2352, data_offset: 16, base_offset: 0 },
        SectorLayout { stride: 2352, data_offset: 24, base_offset: 0 },
        SectorLayout { stride: 2352, data_offset: 0, base_offset: 0 },
        // Mode 2 2336 (оба варианта смещения)
        SectorLayout { stride: 2336, data_offset: 16, base_offset: 0 },
        SectorLayout { stride: 2336, data_offset: 8, base_offset: 0 },
        // MDF с 96-байтовым subchannel
        SectorLayout { stride: 2448, data_offset: 16, base_offset: 0 },
        SectorLayout { stride: 2448, data_offset: 24, base_offset: 0 },
    ]
}

fn detect_layout(file: &File, len: u64) -> Result<SectorLayout> {
    for layout in candidate_layouts() {
        if has_valid_descriptors(file, len, &layout) {
            return Ok(layout);
        }
    }

    // Запасной путь: ищем стандартный ID (CD001 или BEA01) в начале файла
    // и восстанавливаем base_offset. Это находит NRG/CUE/нестандартный
    // pregap, даже если таблица кандидатов не содержит точного смещения.
    let window_len = len.min(32 * 1024 * 1024) as usize;
    if window_len > 64 {
        let mut window = vec![0u8; window_len];
        let mut read = 0usize;
        while read < window_len {
            let count = file.read_at(&mut window[read..], read as u64)?;
            if count == 0 {
                break;
            }
            read += count;
        }
        window.truncate(read);

        let mut search = 0usize;
        while let Some(found) = next_volume_marker(&window, search) {
            let type_offset = found.checked_sub(1);
            if let Some(type_offset) = type_offset {
                for base in candidate_layouts() {
                    let header_bytes = 16u64
                        .checked_mul(base.stride)
                        .and_then(|value| value.checked_add(base.data_offset));
                    let Some(header_bytes) = header_bytes else {
                        continue;
                    };
                    if (type_offset as u64) < header_bytes {
                        continue;
                    }
                    let start = type_offset as u64 - header_bytes;
                    let layout = SectorLayout { base_offset: start, ..base };
                    if has_valid_descriptors(file, len, &layout) {
                        return Ok(layout);
                    }
                }
            }
            search = found + 5;
        }
    }

    bail!("CD001/BEA01 не найден: формат образа не поддерживается")
}

/// Ближайший маркер стандартного ID (CD001 или BEA01) начиная с `start`.
fn next_volume_marker(window: &[u8], start: usize) -> Option<usize> {
    let slice = window.get(start..)?;
    let cd001 = slice.windows(5).position(|part| part == b"CD001").map(|pos| start + pos);
    let bea01 = slice.windows(5).position(|part| part == b"BEA01").map(|pos| start + pos);
    match (cd001, bea01) {
        (Some(left), Some(right)) => Some(left.min(right)),
        (Some(left), None) => Some(left),
        (None, Some(right)) => Some(right),
        (None, None) => None,
    }
}

fn data_offsets_for_stride(stride: u64, preferred: u64) -> Vec<u64> {
    let mut offsets = vec![preferred];
    for layout in candidate_layouts() {
        if layout.stride == stride && !offsets.contains(&layout.data_offset) {
            offsets.push(layout.data_offset);
        }
    }
    offsets
}

fn mode_layout(mode: &str) -> Option<(u64, u64)> {
    let mode = mode.to_ascii_uppercase();
    let (kind, sector) = mode.split_once('/')?;
    let stride: u64 = sector.trim().parse().ok()?;
    let offset = match (kind, stride) {
        ("MODE1", 2048) => 0,
        ("MODE1", 2352) => 16,
        ("MODE1", 2448) => 16,
        ("MODE2", 2048) => 0,
        ("MODE2", 2336) => 8,
        ("MODE2", 2352) => 24,
        ("MODE2", 2448) => 24,
        _ => return None,
    };
    Some((stride, offset))
}

#[derive(Debug, Clone)]
struct CueTrack {
    file: String,
    mode: String,
    start_frames: u64,
}

const CUE_FILE: &str = "FILE";
const CUE_TRACK: &str = "TRACK";
const CUE_INDEX: &str = "INDEX";
const CUE_REM: &str = "REM";
const CUE_INDEX_FIRST: u8 = 1;

fn push_track(
    tracks: &mut Vec<CueTrack>,
    file: &Option<String>,
    mode: &mut Option<String>,
    index: &mut Option<u64>,
) {
    if let (Some(file), Some(track_mode)) = (file.clone(), mode.take()) {
        tracks.push(CueTrack {
            file,
            mode: track_mode,
            start_frames: index.take().unwrap_or(0),
        });
    }
    *index = None;
}

/// CUE-листы от Windows-инструментов часто приходят с UTF-8 BOM или UTF-16LE.
fn decode_cue_text(bytes: &[u8]) -> String {
    if let Some(body) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return encoding_rs::UTF_16LE.decode(body).0.into_owned();
    }
    let text = String::from_utf8_lossy(bytes);
    text.strip_prefix('\u{feff}').unwrap_or(&text).to_string()
}

fn parse_cue_tracks(text: &str) -> Vec<CueTrack> {
    let mut tracks: Vec<CueTrack> = Vec::new();
    let mut current_file: Option<String> = None;
    let mut current_mode: Option<String> = None;
    let mut current_index: Option<u64> = None;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.to_ascii_uppercase().starts_with(CUE_REM) {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let keyword = parts.next().unwrap_or("");
        let rest = parts.next().unwrap_or("").trim();

        if keyword.eq_ignore_ascii_case(CUE_FILE) {
            push_track(&mut tracks, &current_file, &mut current_mode, &mut current_index);
            current_file = parse_cue_file_name(rest);
            continue;
        }
        if keyword.eq_ignore_ascii_case(CUE_TRACK) {
            push_track(&mut tracks, &current_file, &mut current_mode, &mut current_index);
            let mut fields = rest.split_whitespace();
            let _track_number = fields.next();
            current_mode = Some(fields.next().unwrap_or("").to_string());
            continue;
        }
        if keyword.eq_ignore_ascii_case(CUE_INDEX) {
            let mut fields = rest.split_whitespace();
            let index_number = fields.next().and_then(|value| value.parse::<u8>().ok());
            if index_number == Some(CUE_INDEX_FIRST) {
                current_index = fields.next().and_then(parse_msf);
            }
        }
    }
    push_track(&mut tracks, &current_file, &mut current_mode, &mut current_index);
    tracks
}

fn parse_cue(path: &Path) -> Result<Vec<CueTrack>> {
    let bytes = std::fs::read(path).with_context(|| format!("read CUE {}", path.display()))?;
    let text = decode_cue_text(&bytes);
    let mut tracks = parse_cue_tracks(&text);
    tracks.retain(|track| mode_layout(&track.mode).is_some());
    if tracks.is_empty() {
        bail!("CUE {}: нет data-дорожки MODE1/MODE2", path.display());
    }
    Ok(tracks)
}

fn parse_cue_file_name(rest: &str) -> Option<String> {
    let trimmed = rest.trim();
    if trimmed.is_empty() {
        return None;
    }
    let first = trimmed.as_bytes()[0] as char;
    if first == '"' || first == '\'' {
        let quote = first;
        let mut name = String::new();
        let mut chars = trimmed[1..].chars();
        while let Some(ch) = chars.next() {
            if ch == quote {
                break;
            }
            name.push(ch);
        }
        if !name.is_empty() {
            return Some(name);
        }
    }
    // Без кавычек: имя до последнего пробела перед типом (BINARY/WAVE/...).
    let mut parts = trimmed.rsplitn(2, char::is_whitespace);
    let tail = parts.next().unwrap_or("");
    let head = parts.next().unwrap_or(trimmed);
    if tail.eq_ignore_ascii_case("BINARY")
        || tail.eq_ignore_ascii_case("WAVE")
        || tail.eq_ignore_ascii_case("MOTOROLA")
        || tail.eq_ignore_ascii_case("MP3")
        || tail.eq_ignore_ascii_case("AIFF")
    {
        return Some(head.trim().to_string());
    }
    Some(trimmed.to_string())
}

fn parse_msf(value: &str) -> Option<u64> {
    let mut parts = value.split(':');
    let minutes = parts.next()?.parse::<u64>().ok()?;
    let seconds = parts.next()?.parse::<u64>().ok()?;
    let frames = parts.next()?.parse::<u64>().ok()?;
    Some((minutes * 60 + seconds) * 75 + frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cue_msf_and_mode_layout() {
        assert_eq!(parse_msf("00:02:00"), Some(150));
        assert_eq!(parse_msf("01:02:03"), Some((62 * 75) + 3));
        assert_eq!(mode_layout("MODE1/2352"), Some((2352, 16)));
        assert_eq!(mode_layout("MODE2/2448"), Some((2448, 24)));
        assert_eq!(mode_layout("AUDIO"), None);
    }

    #[test]
    fn cue_file_name_quotes_and_spaces() {
        assert_eq!(parse_cue_file_name("\"Yuri's Revenge.bin\" BINARY"), Some("Yuri's Revenge.bin".to_string()));
        assert_eq!(parse_cue_file_name("game disc.bin BINARY"), Some("game disc.bin".to_string()));
    }

    #[test]
    fn cue_with_bom_and_utf16le() {
        let text = "FILE \"disc.bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:02:00\n";
        let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
        utf8_bom.extend_from_slice(text.as_bytes());
        let tracks = parse_cue_tracks(&decode_cue_text(&utf8_bom));
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].file, "disc.bin");
        assert_eq!(tracks[0].mode, "MODE2/2352");
        assert_eq!(tracks[0].start_frames, 150);

        let mut utf16 = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            utf16.extend_from_slice(&unit.to_le_bytes());
        }
        let tracks = parse_cue_tracks(&decode_cue_text(&utf16));
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].start_frames, 150);
    }
}
