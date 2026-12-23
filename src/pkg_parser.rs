//! Parsing binaire des fichiers .pkg de la PlayStation 4 et PlayStation 5.
//!
//! OPTIMISÉ : Utilise des lectures ciblées (seek + read) au lieu de charger
//! le fichier entier en mémoire. Les fichiers PKG / exFAT peuvent faire 20-100 Go :
//! seuls les headers, la table d'entrées et les fichiers internes nécessaires
//! (param.sfo / param.json ~1-10 Ko, icon0.png ~50 Ko) sont lus.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::sfo_parser::{
    detect_region, find_param, get_category_name, SFOError, SFOParser, SfoValue,
};

// ─── Constantes ───────────────────────────────────────────────────────────────

const PKG_MAGIC: &[u8; 4] = b"\x7FCNT";
const PS5_FIH_MAGIC: &[u8; 4] = b"\x7FFIH";
const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

// IDs des entrées dans la table CNT (PS4 / PS5)
const ENTRY_ID_ENTRY_NAMES: u32 = 0x0200;
const ENTRY_ID_PARAM_SFO: u32 = 0x1000;
const ENTRY_ID_ICON0_PNG: u32 = 0x1200;
const ENTRY_ID_PARAM_JSON: u32 = 0x2000;

// Limites défensives pour éviter toute allocation excessive sur fichier corrompu
const MAX_SFO_SIZE: u32 = 4 * 1024 * 1024;
const MAX_JSON_SIZE: u32 = 4 * 1024 * 1024;
const MAX_NAMES_SIZE: u32 = 1024 * 1024;
const MAX_ICON_SIZE: u32 = 16 * 1024 * 1024;
const MAX_ZSTD_FULL_BYTES: u64 = 256 * 1024 * 1024;
const TABLE_CHUNK_ENTRIES: usize = 64;

// ─── Classes de données ──────────────────────────────────────────────────────

/// Représente une entrée dans la table des fichiers du PKG CNT.
#[derive(Clone, Copy)]
struct PKGEntry {
    id: u32,
    filename_offset: u32,
    data_offset: u32,
    data_size: u32,
}

/// Contient les informations extraites d'un fichier PKG (représentation compacte).
#[derive(Debug, Default)]
pub struct PKGInfo {
    pub content_id: Box<str>,
    pub file_size: u64,

    // Données extraites (triées par clé ; icon_data libéré dès décodage)
    pub sfo_params: Vec<(Box<str>, SfoValue)>,
    pub icon_data: Option<Vec<u8>>,
    pub platform: Box<str>,
    pub backport: Box<str>,

    // Informations dérivées
    pub title: Box<str>,
    pub region: Box<str>,
    pub app_version: Box<str>,
    pub firmware_version: Box<str>,
    pub category: Box<str>,
    pub category_name: Box<str>,
    pub is_fake_pkg: bool, // FPKG ou PKG officiel

    // Présentation (remplis par `game::load`)
    pub file_name: Box<str>,
    pub format: Box<str>,
    pub details: Vec<(Box<str>, Box<str>)>,
}

#[derive(Debug, Clone)]
pub struct PKGError(pub String);

impl fmt::Display for PKGError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for PKGError {}

impl From<SFOError> for PKGError {
    fn from(e: SFOError) -> Self {
        PKGError(format!("param.sfo parse error: {e}"))
    }
}

// ─── Parseur PKG (lecture streaming) ─────────────────────────────────────────

pub struct PKGParser {
    sfo_parser: SFOParser,
}

impl PKGParser {
    pub fn new() -> Self {
        Self {
            sfo_parser: SFOParser::new(),
        }
    }

    /// Parse un fichier PKG (PS4 CNT / PS5 FIH+CNT), un dump de dossier,
    /// une image exFAT ou une archive ZSTD.
    pub fn parse(&self, path: impl AsRef<Path>) -> Result<PKGInfo, PKGError> {
        let path = path.as_ref();

        // Cas DUMP PS4/PS5 : dossier contenant sce_sys/param.sfo ou sce_sys/param.json
        if path.is_dir() {
            return self.parse_dump_dir(path);
        }

        // Détection EXFAT / ZSTD sans charger tout le fichier
        let mut probe = [0u8; 12];
        if let Ok(mut pf) = File::open(path) {
            if pf.read_exact(&mut probe).is_ok() {
                if &probe[3..11] == b"EXFAT   " {
                    return self.parse_exfat(path);
                }
                if probe[0..4] == [0x28, 0xB5, 0x2F, 0xFD] {
                    return self.parse_zstd(path);
                }
            }
        }

        let mut f = File::open(path).map_err(|e| PKGError(format!("Unable to read file: {e}")))?;

        let file_size = f
            .seek(SeekFrom::End(0))
            .map_err(|e| PKGError(format!("Unable to read file: {e}")))?;
        f.seek(SeekFrom::Start(0))
            .map_err(|e| PKGError(format!("Unable to read file: {e}")))?;

        if file_size < 0x100 {
            return Err(PKGError("File too small to be a valid PKG.".into()));
        }

        let mut header = [0u8; 256];
        let has_header = f.read_exact(&mut header).is_ok();
        let is_fih = has_header && &header[0..4] == PS5_FIH_MAGIC;
        let is_cnt = has_header && &header[0..4] == PKG_MAGIC;

        let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");

        // ── Cas PS5 natif : en-tête externe \x7FFIH ──
        if is_fih {
            let fih_is_fake = (header[0x05] & 0x80) == 0;
            let cnt_offset = u64_le(&header, 0x58);
            let mut fallback_cid = String::new();
            let mut fallback_icon: Option<Vec<u8>> = None;

            if cnt_offset >= 0x100 && cnt_offset.saturating_add(0x100) <= file_size {
                if let Ok(mut info) = self.parse_cnt_streaming(&mut f, cnt_offset, file_size) {
                    if !info.sfo_params.is_empty() {
                        info.is_fake_pkg = fih_is_fake;
                        if info.platform.is_empty() {
                            info.platform = "PS5".into();
                        }
                        if info.backport.is_empty() {
                            info.backport = extract_backport(file_name).into_boxed_str();
                        }
                        return Ok(info);
                    }
                    if !info.content_id.is_empty() {
                        fallback_cid = info.content_id.into_string();
                    }
                    fallback_icon = info.icon_data.take();
                }
            }

            // Scan défensif des premiers Mo (CNT embarqué non pointé par 0x58, SFO ou JSON)
            if let Some(mut info) = self.scan_embedded_cnt(&mut f, file_size, true, fih_is_fake) {
                if info.backport.is_empty() {
                    info.backport = extract_backport(file_name).into_boxed_str();
                }
                if info.icon_data.is_none() {
                    info.icon_data = fallback_icon.take();
                }
                return Ok(info);
            }

            if let Some((params, is_json)) = self.scan_metadata(&mut f, file_size) {
                let mut info = PKGInfo {
                    content_id: fallback_cid.clone().into_boxed_str(),
                    file_size,
                    icon_data: fallback_icon.take(),
                    is_fake_pkg: fih_is_fake,
                    platform: if is_json { "PS5".into() } else { Box::default() },
                    backport: extract_backport(file_name).into_boxed_str(),
                    ..Default::default()
                };
                fill_info_from_params(&mut info, &params);
                if info.platform.is_empty() {
                    info.platform = "PS5".into();
                }
                if info.content_id.is_empty() && !fallback_cid.is_empty() {
                    info.content_id = fallback_cid.into_boxed_str();
                }
                if info.region.is_empty() {
                    info.region = detect_region(&info.content_id).into_boxed_str();
                }
                if info.title.is_empty() {
                    info.title = "Unknown title".into();
                }
                return Ok(info);
            }

            // Retail/chiffré : au moins le Content ID de l'en-tête CNT embarqué
            if !fallback_cid.is_empty() {
                let mut info = PKGInfo {
                    region: detect_region(&fallback_cid).into_boxed_str(),
                    content_id: fallback_cid.into_boxed_str(),
                    file_size,
                    icon_data: fallback_icon,
                    title: "Unknown title".into(),
                    is_fake_pkg: fih_is_fake,
                    platform: "PS5".into(),
                    backport: extract_backport(file_name).into_boxed_str(),
                    ..Default::default()
                };
                if info.region.is_empty() {
                    info.region = "Unknown".into();
                }
                return Ok(info);
            }

            return Err(PKGError(
                "No param.sfo or param.json found in PS5 PKG (package may be encrypted).".into(),
            ));
        }

        // ── Cas CNT (PS4 ou PS5 autonome) ──
        if is_cnt {
            let cid_raw = &header[0x40..0x40 + 36];
            let cid_end = cid_raw.iter().position(|&b| b == 0).unwrap_or(cid_raw.len());
            let content_id = String::from_utf8_lossy(&cid_raw[..cid_end]).into_owned();
            let pkg_revision = u16_be(&header, 0x004);
            let is_fake_pkg = (pkg_revision & 0x8000) == 0;
            let mut fallback_icon: Option<Vec<u8>> = None;

            // 1) Table d'entrées CNT exacte (supporte param.sfo 0x1000, param.json 0x2000, ENTRY_NAMES 0x0200)
            if let Ok(mut info) = self.parse_cnt_streaming(&mut f, 0, file_size) {
                if !info.sfo_params.is_empty() {
                    if info.backport.is_empty() {
                        info.backport = extract_backport(file_name).into_boxed_str();
                    }
                    return Ok(info);
                }
                fallback_icon = info.icon_data.take();
            }

            // 2) Fallback : scanner les premiers Mo à la recherche de \x00PSF ou param.json
            if let Some((params, is_json)) = self.scan_metadata(&mut f, file_size) {
                let mut info = PKGInfo {
                    content_id: content_id.clone().into_boxed_str(),
                    file_size,
                    icon_data: fallback_icon.take(),
                    is_fake_pkg,
                    platform: if is_json || content_id.contains("PPSA") {
                        "PS5".into()
                    } else {
                        Box::default()
                    },
                    backport: extract_backport(file_name).into_boxed_str(),
                    ..Default::default()
                };
                fill_info_from_params(&mut info, &params);
                if info.content_id.is_empty() && !content_id.is_empty() {
                    info.content_id = content_id.clone().into_boxed_str();
                }
                if info.region.is_empty() {
                    info.region = detect_region(&info.content_id).into_boxed_str();
                }
                if info.icon_data.is_none() {
                    self.try_extract_icon(&mut f, 0, file_size, &mut info);
                }
                if info.title.is_empty() {
                    info.title = "Unknown title".into();
                }
                return Ok(info);
            }

            // 3) Fallback retail/chiffré : uniquement le Content ID de l'en-tête CNT
            if !content_id.is_empty() {
                let mut info = PKGInfo {
                    region: detect_region(&content_id).into_boxed_str(),
                    platform: if content_id.contains("PPSA") {
                        "PS5".into()
                    } else {
                        "PS4".into()
                    },
                    content_id: content_id.into_boxed_str(),
                    file_size,
                    icon_data: fallback_icon,
                    title: "Unknown title".into(),
                    is_fake_pkg,
                    backport: extract_backport(file_name).into_boxed_str(),
                    ..Default::default()
                };
                if info.icon_data.is_none() {
                    self.try_extract_icon(&mut f, 0, file_size, &mut info);
                }
                return Ok(info);
            }
        }

        // ── Autre conteneur brut : scan SFO / param.json dans les premiers Mo ──
        if let Some((params, is_json)) = self.scan_metadata(&mut f, file_size) {
            let mut info = PKGInfo {
                file_size,
                platform: if is_json { "PS5".into() } else { Box::default() },
                backport: extract_backport(file_name).into_boxed_str(),
                ..Default::default()
            };
            fill_info_from_params(&mut info, &params);
            if info.region.is_empty() {
                info.region = detect_region(&info.content_id).into_boxed_str();
            }
            if info.title.is_empty() {
                info.title = "Unknown title".into();
            }
            return Ok(info);
        }

        Err(PKGError("No param.sfo or param.json found in file.".into()))
    }

    fn parse_dump_dir(&self, dir: &Path) -> Result<PKGInfo, PKGError> {
        let sfo_path = dir.join("sce_sys").join("param.sfo");
        let json_path = dir.join("sce_sys").join("param.json");
        let (params, is_json, meta_len) = if sfo_path.is_file() {
            let data = std::fs::read(&sfo_path)
                .map_err(|e| PKGError(format!("Unable to read file: {e}")))?;
            let params = self.sfo_parser.parse(&data).map_err(PKGError::from)?;
            (params, false, data.len() as u64)
        } else if json_path.is_file() {
            let data = std::fs::read(&json_path)
                .map_err(|e| PKGError(format!("Unable to read file: {e}")))?;
            let params = parse_param_json(&data)?;
            (params, true, data.len() as u64)
        } else {
            return Err(PKGError(
                "No sce_sys/param.sfo or sce_sys/param.json found in directory.".into(),
            ));
        };

        let total_size = dir_total_size(dir);
        let mut info = PKGInfo {
            file_size: if total_size > 0 { total_size } else { meta_len },
            platform: if is_json { "PS5".into() } else { Box::default() },
            ..Default::default()
        };
        fill_info_from_params(&mut info, &params);
        if info.backport.is_empty() {
            info.backport =
                extract_backport(dir.file_name().and_then(|s| s.to_str()).unwrap_or(""))
                    .into_boxed_str();
        }

        let icon_path = dir.join("sce_sys").join("icon0.png");
        if icon_path.is_file() {
            if let Ok(bytes) = std::fs::read(&icon_path) {
                if is_valid_png(&bytes) && bytes.len() <= MAX_ICON_SIZE as usize {
                    info.icon_data = Some(bytes);
                }
            }
        }
        if info.title.is_empty() {
            info.title = "Unknown title".into();
        }
        if info.region.is_empty() {
            info.region = detect_region(&info.content_id).into_boxed_str();
        }
        Ok(info)
    }

    fn parse_exfat(&self, path: &Path) -> Result<PKGInfo, PKGError> {
        let mut file = File::open(path).map_err(|e| PKGError(format!("Unable to read file: {e}")))?;
        let file_size = file
            .seek(SeekFrom::End(0))
            .map_err(|e| PKGError(format!("Unable to read file: {e}")))?;
        file.seek(SeekFrom::Start(0))
            .map_err(|e| PKGError(format!("Unable to read file: {e}")))?;
        let fs = ExFat::from_file(file, file_size)
            .ok_or_else(|| PKGError("Invalid exFAT image.".into()))?;
        self.info_from_exfat(&fs, file_size, path)
    }

    fn info_from_exfat(&self, fs: &ExFat<'_>, file_size: u64, path: &Path) -> Result<PKGInfo, PKGError> {
        let (params, is_json) = if let Some(sfo_bytes) = fs.find_param_sfo() {
            (self.sfo_parser.parse(&sfo_bytes).map_err(PKGError::from)?, false)
        } else if let Some(json_bytes) = fs.find_param_json() {
            (parse_param_json(&json_bytes)?, true)
        } else {
            return Err(PKGError(
                "No param.sfo or param.json found in exFAT image.".into(),
            ));
        };

        let mut info = PKGInfo {
            file_size,
            platform: if is_json { "PS5".into() } else { Box::default() },
            ..Default::default()
        };
        fill_info_from_params(&mut info, &params);
        if info.backport.is_empty() {
            info.backport =
                extract_backport(path.file_name().and_then(|s| s.to_str()).unwrap_or(""))
                    .into_boxed_str();
        }
        if let Some(icon) = fs.find_path(&["sce_sys", "icon0.png"]) {
            if is_valid_png(&icon) && icon.len() <= MAX_ICON_SIZE as usize {
                info.icon_data = Some(icon);
            }
        }
        if info.title.is_empty() {
            info.title = "Unknown title".into();
        }
        if info.region.is_empty() {
            info.region = detect_region(&info.content_id).into_boxed_str();
        }
        Ok(info)
    }

    fn parse_zstd(&self, path: &Path) -> Result<PKGInfo, PKGError> {
        let file_len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let head = zstd_head(path)
            .ok_or_else(|| PKGError("Unable to decompress zstd file.".into()))?;
        if let Ok(info) = self.parse_bytes(&head, path) {
            return Ok(info);
        }
        if file_len > 0 && file_len <= MAX_ZSTD_FULL_BYTES {
            if let Some(full) = zstd_full(path) {
                return self.parse_bytes(&full, path);
            }
        }
        Err(PKGError(
            "No param.sfo or param.json found in zstd archive.".into(),
        ))
    }

    fn parse_bytes(&self, b: &[u8], path: &Path) -> Result<PKGInfo, PKGError> {
        let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");

        // EXFAT image
        if b.get(3..11) == Some(b"EXFAT   ") {
            let fs = ExFat::new(b).ok_or_else(|| PKGError("Invalid exFAT image.".into()))?;
            return self.info_from_exfat(&fs, b.len() as u64, path);
        }

        // Scan SFO signature
        if let Some((params, is_json)) = self.scan_metadata_slice(b) {
            let mut content_id = String::new();
            let mut is_fake_pkg = false;
            if b.get(0..4) == Some(PKG_MAGIC) && b.len() >= 0x64 {
                let cid_raw = &b[0x40..0x40 + 36];
                let cid_end = cid_raw.iter().position(|&c| c == 0).unwrap_or(cid_raw.len());
                content_id = String::from_utf8_lossy(&cid_raw[..cid_end]).into_owned();
                let pkg_revision = u16_be(b, 0x004);
                is_fake_pkg = (pkg_revision & 0x8000) == 0;
            } else if b.get(0..4) == Some(PS5_FIH_MAGIC) && b.len() >= 6 {
                is_fake_pkg = (b[0x05] & 0x80) == 0;
            }
            let mut info = PKGInfo {
                content_id: content_id.clone().into_boxed_str(),
                file_size: b.len() as u64,
                is_fake_pkg,
                platform: if is_json { "PS5".into() } else { Box::default() },
                backport: extract_backport(file_name).into_boxed_str(),
                ..Default::default()
            };
            fill_info_from_params(&mut info, &params);
            if info.content_id.is_empty() && !content_id.is_empty() {
                info.content_id = content_id.into_boxed_str();
            }
            if info.title.is_empty() {
                info.title = "Unknown title".into();
            }
            if info.region.is_empty() {
                info.region = detect_region(&info.content_id).into_boxed_str();
            }
            return Ok(info);
        }

        // TAR archive (ustar)
        if b.get(257..262) == Some(b"ustar") {
            if let Ok(archive) = tar::Archive::new(std::io::Cursor::new(b)).entries() {
                let mut found_params: Option<(Vec<(Box<str>, SfoValue)>, bool)> = None;
                let mut found_icon: Option<Vec<u8>> = None;
                for entry in archive.flatten() {
                    let Ok(p) = entry.path() else {
                        continue;
                    };
                    let pstr = p.to_string_lossy().to_ascii_lowercase();
                    if found_params.is_none()
                        && (pstr.ends_with("sce_sys/param.sfo") || pstr.ends_with("param.sfo"))
                    {
                        let mut data = Vec::new();
                        if entry.take(MAX_SFO_SIZE as u64).read_to_end(&mut data).is_ok() {
                            if let Ok(params) = self.sfo_parser.parse(&data) {
                                if find_param(&params, "TITLE_ID").is_some() {
                                    found_params = Some((params, false));
                                }
                            }
                        }
                    } else if found_params.is_none()
                        && (pstr.ends_with("sce_sys/param.json") || pstr.ends_with("param.json"))
                    {
                        let mut data = Vec::new();
                        if entry
                            .take(MAX_JSON_SIZE as u64)
                            .read_to_end(&mut data)
                            .is_ok()
                        {
                            if let Ok(params) = parse_param_json(&data) {
                                found_params = Some((params, true));
                            }
                        }
                    } else if found_icon.is_none() && pstr.ends_with("sce_sys/icon0.png") {
                        let mut data = Vec::new();
                        if entry
                            .take(MAX_ICON_SIZE as u64)
                            .read_to_end(&mut data)
                            .is_ok()
                            && is_valid_png(&data)
                        {
                            found_icon = Some(data);
                        }
                    }
                    if found_params.is_some() && found_icon.is_some() {
                        break;
                    }
                }
                if let Some((params, is_json)) = found_params {
                    let mut info = PKGInfo {
                        file_size: b.len() as u64,
                        icon_data: found_icon,
                        platform: if is_json { "PS5".into() } else { Box::default() },
                        backport: extract_backport(file_name).into_boxed_str(),
                        ..Default::default()
                    };
                    fill_info_from_params(&mut info, &params);
                    if info.title.is_empty() {
                        info.title = "Unknown title".into();
                    }
                    if info.region.is_empty() {
                        info.region = detect_region(&info.content_id).into_boxed_str();
                    }
                    return Ok(info);
                }
            }
        }

        Err(PKGError("No param.sfo or param.json found in data.".into()))
    }

    fn scan_embedded_cnt(
        &self,
        f: &mut File,
        file_size: u64,
        is_ps5: bool,
        is_fake_override: bool,
    ) -> Option<PKGInfo> {
        const SCAN: usize = 16 * 1024 * 1024;
        let n = file_size.min(SCAN as u64) as usize;
        if n < 0x100 {
            return None;
        }
        let mut buf = vec![0u8; n];
        f.seek(SeekFrom::Start(0x100)).ok()?;
        let read = f.read(&mut buf).ok()?;
        buf.truncate(read);

        let mut pos = 0usize;
        while pos + 0x100 <= buf.len() {
            match buf[pos..].windows(4).position(|w| w == PKG_MAGIC) {
                Some(rel) => {
                    let abs_buf = pos + rel;
                    let cnt_off = 0x100 + abs_buf as u64;
                    if cnt_off + 0x100 <= file_size && looks_like_cnt_header(&buf[abs_buf..], file_size.saturating_sub(cnt_off)) {
                        if let Ok(mut info) = self.parse_cnt_streaming(f, cnt_off, file_size) {
                            if !info.sfo_params.is_empty() {
                                if is_ps5 {
                                    info.is_fake_pkg = is_fake_override;
                                    if info.platform.is_empty() {
                                        info.platform = "PS5".into();
                                    }
                                }
                                return Some(info);
                            }
                        }
                    }
                    pos = abs_buf + 4;
                }
                None => break,
            }
        }
        None
    }

    fn scan_metadata(&self, f: &mut File, file_size: u64) -> Option<(Vec<(Box<str>, SfoValue)>, bool)> {
        const SCAN: usize = 16 * 1024 * 1024;
        let n = file_size.min(SCAN as u64) as usize;
        if n < 4 {
            return None;
        }
        let mut buf = vec![0u8; n];
        f.seek(SeekFrom::Start(0)).ok()?;
        let read = f.read(&mut buf).ok()?;
        if read < 4 {
            return None;
        }
        buf.truncate(read);
        self.scan_metadata_slice(&buf)
    }

    fn scan_metadata_slice(&self, buf: &[u8]) -> Option<(Vec<(Box<str>, SfoValue)>, bool)> {
        // 1) Scan SFO (\x00PSF)
        let mut pos = 0usize;
        while pos < buf.len() {
            match buf[pos..].windows(4).position(|w| w == b"\x00PSF") {
                Some(rel) => {
                    let abs = pos + rel;
                    if let Ok(params) = self.sfo_parser.parse(&buf[abs..]) {
                        if find_param(&params, "TITLE_ID").is_some() {
                            return Some((params, false));
                        }
                    }
                    pos = abs + 1;
                }
                None => break,
            }
        }

        // 2) Scan PS5 param.json heuristique (présence de "titleId" ou "requiredSystemSoftwareVersion")
        if let Some(params) = scan_param_json_slice(buf) {
            return Some((params, true));
        }

        None
    }

    fn try_extract_icon(&self, f: &mut File, base_offset: u64, file_size: u64, info: &mut PKGInfo) {
        if base_offset.saturating_add(0x100) > file_size {
            return;
        }
        let mut header = [0u8; 256];
        if f.seek(SeekFrom::Start(base_offset)).is_err() {
            return;
        }
        if f.read_exact(&mut header).is_err() {
            return;
        }
        if &header[0..4] != PKG_MAGIC {
            return;
        }
        let pkg_table_offset = u32_be(&header, 0x018);
        let pkg_entry_count = u32_be(&header, 0x010);
        let pkg_file_count = u32_be(&header, 0x00C);

        let container_size = file_size.saturating_sub(base_offset);
        let mut rel_table_offset = pkg_table_offset as u64;
        let mut entry_count = pkg_entry_count as usize;
        if (rel_table_offset == 0 || entry_count == 0) && base_offset == 0 {
            if container_size > 0x2B50 {
                rel_table_offset = 0x2B30;
            } else if container_size > 0x1000 + 32 {
                rel_table_offset = 0x1000;
            } else {
                return;
            }
            entry_count = if pkg_file_count > 0 {
                pkg_file_count.min(50) as usize
            } else {
                50
            };
        }
        let table_offset = match base_offset.checked_add(rel_table_offset) {
            Some(o) if o < file_size => o,
            _ => return,
        };
        let max_entries_in_file = (file_size.saturating_sub(table_offset) / 32) as usize;
        let entries_to_scan = entry_count.min(max_entries_in_file);
        if f.seek(SeekFrom::Start(table_offset)).is_err() {
            return;
        }

        let mut chunk_buf = [0u8; 32 * TABLE_CHUNK_ENTRIES];
        let mut remaining = entries_to_scan;
        let mut icon_entry: Option<PKGEntry> = None;
        while remaining > 0 {
            let batch = remaining.min(TABLE_CHUNK_ENTRIES);
            let bytes = batch * 32;
            if f.read_exact(&mut chunk_buf[..bytes]).is_err() {
                return;
            }
            for i in 0..batch {
                let pos = i * 32;
                let entry_id = u32_be(&chunk_buf, pos);
                if entry_id == ENTRY_ID_ICON0_PNG {
                    icon_entry = Some(PKGEntry {
                        id: entry_id,
                        filename_offset: u32_be(&chunk_buf, pos + 4),
                        data_offset: u32_be(&chunk_buf, pos + 16),
                        data_size: u32_be(&chunk_buf, pos + 20),
                    });
                    break;
                }
            }
            if icon_entry.is_some() {
                break;
            }
            remaining -= batch;
        }

        if let Some(icon) = icon_entry {
            if let Some(bytes) = read_entry_checked(f, base_offset, file_size, icon, MAX_ICON_SIZE) {
                if is_valid_png(&bytes) {
                    info.icon_data = Some(bytes);
                }
            }
        }
    }

    fn parse_cnt_streaming(
        &self,
        f: &mut File,
        base_offset: u64,
        file_size: u64,
    ) -> Result<PKGInfo, ReadOrPkgError> {
        if base_offset.saturating_add(0x100) > file_size {
            return Err(ReadOrPkgError::Pkg(PKGError(
                "Truncated CNT header.".into(),
            )));
        }

        f.seek(SeekFrom::Start(base_offset))
            .map_err(ReadOrPkgError::Read)?;

        let mut info = PKGInfo {
            file_size,
            ..Default::default()
        };

        // ── Header (256 octets sur la pile) ──
        let mut header = [0u8; 256];
        f.read_exact(&mut header).map_err(ReadOrPkgError::Read)?;

        if &header[0..4] != PKG_MAGIC {
            return Err(ReadOrPkgError::Pkg(PKGError(format!(
                "Invalid PKG magic: {} (expected: {} = \\x7FCNT)",
                hex_slice(&header[0..4]),
                hex_slice(PKG_MAGIC)
            ))));
        }

        let pkg_file_count = u32_be(&header, 0x00C);
        let pkg_entry_count = u32_be(&header, 0x010);
        let pkg_table_offset = u32_be(&header, 0x018);

        // Content ID (offset 0x40, 36 octets)
        let cid_raw = &header[0x40..0x40 + 36];
        let cid_end = cid_raw.iter().position(|&b| b == 0).unwrap_or(cid_raw.len());
        info.content_id = String::from_utf8_lossy(&cid_raw[..cid_end])
            .into_owned()
            .into_boxed_str();

        // Détection FPKG (Fake PKG)
        let pkg_revision = u16_be(&header, 0x004);
        info.is_fake_pkg = (pkg_revision & 0x8000) == 0;

        let container_size = file_size.saturating_sub(base_offset);
        let mut rel_table_offset = pkg_table_offset as u64;
        let mut entry_count = pkg_entry_count as usize;

        if (rel_table_offset == 0 || entry_count == 0) && base_offset == 0 {
            if container_size > 0x2B50 {
                rel_table_offset = 0x2B30;
            } else if container_size > 0x1000 + 32 {
                rel_table_offset = 0x1000;
            } else {
                rel_table_offset = 0;
            }
            entry_count = if pkg_file_count > 0 {
                pkg_file_count.min(50) as usize
            } else {
                50
            };
        }

        let table_offset = base_offset
            .checked_add(rel_table_offset)
            .ok_or_else(|| ReadOrPkgError::Pkg(PKGError("Invalid CNT table offset.".into())))?;
        let max_entries_in_file = (file_size.saturating_sub(table_offset) / 32) as usize;
        let entries_to_scan = entry_count.min(max_entries_in_file);

        f.seek(SeekFrom::Start(table_offset))
            .map_err(ReadOrPkgError::Read)?;

        let mut names_entry: Option<PKGEntry> = None;
        let mut sfo_entry: Option<PKGEntry> = None;
        let mut json_entry: Option<PKGEntry> = None;
        let mut icon_entry: Option<PKGEntry> = None;
        let mut named_candidates: Vec<PKGEntry> = Vec::new();
        let mut chunk_buf = [0u8; 32 * TABLE_CHUNK_ENTRIES];
        let mut remaining = entries_to_scan;

        while remaining > 0 {
            let batch = remaining.min(TABLE_CHUNK_ENTRIES);
            let bytes = batch * 32;
            f.read_exact(&mut chunk_buf[..bytes])
                .map_err(ReadOrPkgError::Read)?;

            for i in 0..batch {
                let pos = i * 32;
                let entry = PKGEntry {
                    id: u32_be(&chunk_buf, pos),
                    filename_offset: u32_be(&chunk_buf, pos + 4),
                    data_offset: u32_be(&chunk_buf, pos + 16),
                    data_size: u32_be(&chunk_buf, pos + 20),
                };
                match entry.id {
                    ENTRY_ID_ENTRY_NAMES => names_entry = Some(entry),
                    ENTRY_ID_PARAM_SFO => sfo_entry = Some(entry),
                    ENTRY_ID_PARAM_JSON => json_entry = Some(entry),
                    ENTRY_ID_ICON0_PNG => icon_entry = Some(entry),
                    _ if entry.filename_offset > 0 && entry.data_size > 0 && named_candidates.len() < 512 => {
                        named_candidates.push(entry);
                    }
                    _ => {}
                }
            }
            remaining -= batch;
        }

        // Résolution par ENTRY_NAMES (0x0200) si ID non standard
        if (sfo_entry.is_none() && json_entry.is_none() || icon_entry.is_none())
            && !named_candidates.is_empty()
        {
            if let Some(ne) = names_entry {
                if let Some(names_buf) =
                    read_entry_checked(f, base_offset, file_size, ne, MAX_NAMES_SIZE)
                {
                    for entry in named_candidates {
                        if let Some(name) = read_cstr(&names_buf, entry.filename_offset as usize) {
                            let lower = name.to_ascii_lowercase();
                            if sfo_entry.is_none()
                                && (lower == "param.sfo" || lower.ends_with("/param.sfo"))
                            {
                                sfo_entry = Some(entry);
                            } else if json_entry.is_none()
                                && (lower == "param.json" || lower.ends_with("/param.json"))
                            {
                                json_entry = Some(entry);
                            } else if icon_entry.is_none()
                                && (lower == "icon0.png" || lower.ends_with("/icon0.png"))
                            {
                                icon_entry = Some(entry);
                            }
                        }
                    }
                }
            }
        }

        // ── Lire param.sfo (PS4) ──
        let mut parsed_meta = false;
        if let Some(sfo) = sfo_entry {
            if let Some(sfo_data) = read_entry_checked(f, base_offset, file_size, sfo, MAX_SFO_SIZE)
            {
                if let Ok(params) = self.sfo_parser.parse(&sfo_data) {
                    fill_info_from_params(&mut info, &params);
                    parsed_meta = true;
                }
            }
        }

        // ── Lire param.json (PS5) ──
        if !parsed_meta {
            if let Some(json) = json_entry {
                if let Some(json_data) =
                    read_entry_checked(f, base_offset, file_size, json, MAX_JSON_SIZE)
                {
                    if let Ok(params) = parse_param_json(&json_data) {
                        info.platform = "PS5".into();
                        fill_info_from_params(&mut info, &params);
                        parsed_meta = true;
                    }
                }
            }
        }

        if info.platform.is_empty() {
            info.platform = if info.content_id.contains("PPSA") || base_offset > 0 {
                "PS5".into()
            } else {
                "PS4".into()
            };
        }
        info.region = detect_region(&info.content_id).into_boxed_str();
        if parsed_meta && info.title.is_empty() {
            info.title = "Unknown title".into();
        }

        // ── Lire icon0.png (typiquement ~50 Ko) ──
        if let Some(icon) = icon_entry {
            if let Some(icon_data) =
                read_entry_checked(f, base_offset, file_size, icon, MAX_ICON_SIZE)
            {
                if is_valid_png(&icon_data) {
                    info.icon_data = Some(icon_data);
                }
            }
        }

        Ok(info)
    }
}

impl Default for PKGParser {
    fn default() -> Self {
        Self::new()
    }
}

enum ReadOrPkgError {
    Read(#[allow(dead_code)] std::io::Error),
    Pkg(#[allow(dead_code)] PKGError),
}

fn read_entry_checked(
    f: &mut File,
    base_offset: u64,
    file_size: u64,
    entry: PKGEntry,
    max_size: u32,
) -> Option<Vec<u8>> {
    if entry.data_size == 0 || entry.data_size > max_size {
        return None;
    }
    let abs_off = base_offset.checked_add(entry.data_offset as u64)?;
    let abs_end = abs_off.checked_add(entry.data_size as u64)?;
    if abs_end > file_size {
        return None;
    }
    f.seek(SeekFrom::Start(abs_off)).ok()?;
    let mut buf = vec![0u8; entry.data_size as usize];
    f.read_exact(&mut buf).ok()?;
    Some(buf)
}

fn read_cstr(buf: &[u8], offset: usize) -> Option<&str> {
    if offset >= buf.len() {
        return None;
    }
    let end = buf[offset..]
        .iter()
        .position(|&b| b == 0)
        .map(|p| offset + p)
        .unwrap_or(buf.len());
    std::str::from_utf8(&buf[offset..end]).ok()
}

fn is_valid_png(bytes: &[u8]) -> bool {
    bytes.len() >= PNG_MAGIC.len() && &bytes[..PNG_MAGIC.len()] == PNG_MAGIC
}

fn looks_like_cnt_header(header: &[u8], remaining: u64) -> bool {
    if header.len() < 0x64 || &header[0..4] != PKG_MAGIC {
        return false;
    }
    let entry_count = u32_be(header, 0x010);
    let table_offset = u32_be(header, 0x018) as u64;
    if entry_count == 0 || entry_count > 10_000 {
        return false;
    }
    let table_end = match table_offset.checked_add(entry_count as u64 * 32) {
        Some(e) => e,
        None => return false,
    };
    table_offset >= 0x40 && table_end <= remaining
}

// ─── Fonctions utilitaires ───────────────────────────────────────────────────

/// Formate une taille de fichier en unité lisible.
pub fn format_file_size(size_bytes: u64) -> String {
    if size_bytes < 1024 {
        format!("{size_bytes} o")
    } else if size_bytes < 1024 * 1024 {
        format!("{:.1} Ko", size_bytes as f64 / 1024.0)
    } else if size_bytes < 1024 * 1024 * 1024 {
        format!("{:.1} Mo", size_bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} Go", size_bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

// ─── Helpers ──────────────────────────────────────────────────────────────────

fn fill_info_from_params(info: &mut PKGInfo, params: &[(Box<str>, SfoValue)]) {
    info.sfo_params = params.to_vec();
    info.title = param_str(params, "TITLE").unwrap_or_else(|| "Unknown title".into());
    info.app_version = param_str(params, "APP_VER").unwrap_or_default();
    info.category = param_str(params, "CATEGORY").unwrap_or_default();
    info.category_name = if !info.category.is_empty() {
        get_category_name(&info.category).into_boxed_str()
    } else {
        Box::default()
    };
    info.firmware_version = param_str(params, "SYSTEM_VER").unwrap_or_default();
    if let Some(cid) = param_str(params, "CONTENT_ID") {
        if !cid.is_empty() {
            info.content_id = cid;
        }
    }
    let title_id = param_str(params, "TITLE_ID").unwrap_or_default();
    if title_id.starts_with("PPSA") || info.content_id.contains("PPSA") {
        info.platform = "PS5".into();
    } else if title_id.starts_with("CUSA") || info.content_id.contains("CUSA") {
        info.platform = "PS4".into();
    } else if info.platform.is_empty() {
        info.platform = "PS4".into();
    }
    info.region = detect_region(&info.content_id).into_boxed_str();
}

fn dir_total_size(dir: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Ok(ft) = entry.file_type() {
                if ft.is_file() {
                    if let Ok(md) = entry.metadata() {
                        total += md.len();
                    }
                } else if ft.is_dir() {
                    total += dir_total_size(&entry.path());
                }
            }
        }
    }
    total
}

fn param_str(params: &[(Box<str>, SfoValue)], key: &str) -> Option<Box<str>> {
    find_param(params, key).map(|v| match v {
        SfoValue::Str(s) => s.clone(),
        SfoValue::Int(i) => i.to_string().into_boxed_str(),
        SfoValue::Hex(s) => s.clone(),
    })
}

fn u16_be(data: &[u8], offset: usize) -> u16 {
    u16::from_be_bytes([data[offset], data[offset + 1]])
}

fn u32_be(data: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

fn u64_le(data: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
        data[offset + 4],
        data[offset + 5],
        data[offset + 6],
        data[offset + 7],
    ])
}

fn zstd_head(path: &Path) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    let dec = zstd::stream::read::Decoder::new(file).ok()?;
    let mut inner = Vec::new();
    dec.take(32 * 1024 * 1024).read_to_end(&mut inner).ok()?;
    Some(inner)
}

fn zstd_full(path: &Path) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    let dec = zstd::stream::read::Decoder::new(file).ok()?;
    let mut inner = Vec::new();
    let mut limited = dec.take(MAX_ZSTD_FULL_BYTES + 1);
    limited.read_to_end(&mut inner).ok()?;
    if inner.len() as u64 > MAX_ZSTD_FULL_BYTES {
        return None;
    }
    Some(inner)
}

// ─── Parseur param.json PS5 (zéro dépendance) ─────────────────────────────────

#[derive(Debug, Clone)]
enum JsonVal {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(#[allow(dead_code)] Vec<JsonVal>),
    Obj(BTreeMap<String, JsonVal>),
}

impl JsonVal {
    fn as_str(&self) -> Option<&str> {
        match self {
            JsonVal::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_obj(&self) -> Option<&BTreeMap<String, JsonVal>> {
        match self {
            JsonVal::Obj(m) => Some(m),
            _ => None,
        }
    }

    fn as_u64(&self) -> Option<u64> {
        match self {
            JsonVal::Num(n) => n.parse::<u64>().ok(),
            _ => None,
        }
    }

    fn to_sfo_value(&self) -> SfoValue {
        match self {
            JsonVal::Str(s) => SfoValue::Str(s.clone().into_boxed_str()),
            JsonVal::Num(n) => {
                if let Ok(v) = n.parse::<u32>() {
                    SfoValue::Int(v)
                } else {
                    SfoValue::Str(n.clone().into_boxed_str())
                }
            }
            JsonVal::Bool(b) => SfoValue::Str(b.to_string().into_boxed_str()),
            JsonVal::Null => SfoValue::Str(String::new().into_boxed_str()),
            JsonVal::Arr(_) | JsonVal::Obj(_) => SfoValue::Str("...".into()),
        }
    }
}

struct JsonParser<'a> {
    b: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> JsonParser<'a> {
    fn new(b: &'a [u8]) -> Self {
        let pos = if b.starts_with(&[0xEF, 0xBB, 0xBF]) {
            3
        } else {
            0
        };
        Self { b, pos, depth: 0 }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.b.len()
            && matches!(self.b[self.pos], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Result<JsonVal, ()> {
        self.skip_ws();
        if self.depth > 32 {
            return Err(());
        }
        match self.peek().ok_or(())? {
            b'{' => self.parse_obj(),
            b'[' => self.parse_arr(),
            b'"' => self.parse_string().map(JsonVal::Str),
            b't' => self.expect_lit(b"true", JsonVal::Bool(true)),
            b'f' => self.expect_lit(b"false", JsonVal::Bool(false)),
            b'n' => self.expect_lit(b"null", JsonVal::Null),
            b'-' | b'0'..=b'9' => self.parse_number().map(JsonVal::Num),
            _ => Err(()),
        }
    }

    fn expect_lit(&mut self, lit: &[u8], val: JsonVal) -> Result<JsonVal, ()> {
        if self.b.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(())
        }
    }

    fn parse_obj(&mut self) -> Result<JsonVal, ()> {
        self.depth += 1;
        self.pos += 1; // '{'
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonVal::Obj(map));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(());
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(());
            }
            self.pos += 1;
            let val = self.parse_value()?;
            map.insert(key, val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(JsonVal::Obj(map));
                }
                _ => return Err(()),
            }
        }
    }

    fn parse_arr(&mut self) -> Result<JsonVal, ()> {
        self.depth += 1;
        self.pos += 1; // '['
        let mut arr = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonVal::Arr(arr));
        }
        loop {
            let val = self.parse_value()?;
            arr.push(val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(JsonVal::Arr(arr));
                }
                _ => return Err(()),
            }
        }
    }

    fn parse_hex4(&mut self) -> Result<u16, ()> {
        let slice = self.b.get(self.pos..self.pos + 4).ok_or(())?;
        let s = std::str::from_utf8(slice).map_err(|_| ())?;
        let v = u16::from_str_radix(s, 16).map_err(|_| ())?;
        self.pos += 4;
        Ok(v)
    }

    fn parse_string(&mut self) -> Result<String, ()> {
        self.pos += 1; // '"'
        let mut out = String::new();
        let mut start = self.pos;
        while self.pos < self.b.len() {
            let c = self.b[self.pos];
            if c == b'"' {
                let s = std::str::from_utf8(&self.b[start..self.pos]).map_err(|_| ())?;
                out.push_str(s);
                self.pos += 1;
                return Ok(out);
            }
            if c == b'\\' {
                let s = std::str::from_utf8(&self.b[start..self.pos]).map_err(|_| ())?;
                out.push_str(s);
                self.pos += 1;
                let esc = *self.b.get(self.pos).ok_or(())?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code)
                            && self.b.get(self.pos..self.pos + 2) == Some(b"\\u")
                        {
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if (0xDC00..=0xDFFF).contains(&low) {
                                let cp = 0x10000
                                    + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                if let Some(ch) = char::from_u32(cp) {
                                    out.push(ch);
                                }
                            }
                        } else if let Some(ch) = char::from_u32(code as u32) {
                            out.push(ch);
                        }
                    }
                    _ => return Err(()),
                }
                start = self.pos;
                continue;
            }
            if c < 0x20 {
                return Err(());
            }
            self.pos += 1;
        }
        Err(())
    }

    fn parse_number(&mut self) -> Result<String, ()> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let d_start = self.pos;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if self.pos == d_start {
            return Err(());
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            let f_start = self.pos;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.pos == f_start {
                return Err(());
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let e_start = self.pos;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
            if self.pos == e_start {
                return Err(());
            }
        }
        std::str::from_utf8(&self.b[start..self.pos])
            .map(|s| s.to_string())
            .map_err(|_| ())
    }
}

fn format_ps5_fw(raw: &str) -> String {
    let trimmed = raw.trim();
    let hex = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"));
    if let Some(h) = hex {
        if h.len() >= 4 && h[0..4].bytes().all(|b| b.is_ascii_digit()) {
            let major = h[0..2].trim_start_matches('0');
            let major = if major.is_empty() { "0" } else { major };
            let minor = &h[2..4];
            return format!("{major}.{minor}");
        }
    }
    trimmed.to_string()
}

fn map_ps5_category(code: u64) -> &'static str {
    match code {
        0 => "gd",
        0x10000 => "al",
        0x10100 | 0x20000 => "gda",
        _ => "",
    }
}

fn extract_ps5_title(obj: &BTreeMap<String, JsonVal>) -> Option<String> {
    let loc = obj.get("localizedParameters")?.as_obj()?;
    if let Some(lang) = loc.get("defaultLanguage").and_then(|v| v.as_str()) {
        if let Some(title) = loc
            .get(lang)
            .and_then(|v| v.as_obj())
            .and_then(|m| m.get("titleName"))
            .and_then(|v| v.as_str())
        {
            if !title.is_empty() {
                return Some(title.to_string());
            }
        }
    }
    if let Some(title) = loc
        .get("en-US")
        .and_then(|v| v.as_obj())
        .and_then(|m| m.get("titleName"))
        .and_then(|v| v.as_str())
    {
        if !title.is_empty() {
            return Some(title.to_string());
        }
    }
    for v in loc.values() {
        if let Some(title) = v
            .as_obj()
            .and_then(|m| m.get("titleName"))
            .and_then(|v| v.as_str())
        {
            if !title.is_empty() {
                return Some(title.to_string());
            }
        }
    }
    None
}

/// Parse un fichier PS5 `param.json` et le mappe vers le format trié clé/valeur de FlowPKG.
pub fn parse_param_json(data: &[u8]) -> Result<Vec<(Box<str>, SfoValue)>, PKGError> {
    let mut parser = JsonParser::new(data);
    let root = parser
        .parse_value()
        .map_err(|_| PKGError("param.json parse error: invalid JSON.".into()))?;
    let obj = root
        .as_obj()
        .ok_or_else(|| PKGError("param.json parse error: root is not an object.".into()))?;

    let mut params: BTreeMap<Box<str>, SfoValue> = BTreeMap::new();

    // Clés canoniques attendues par FlowPKG
    if let Some(title) = extract_ps5_title(obj) {
        params.insert("TITLE".into(), SfoValue::Str(title.into_boxed_str()));
    }
    if let Some(tid) = obj.get("titleId").and_then(|v| v.as_str()) {
        params.insert("TITLE_ID".into(), SfoValue::Str(tid.to_string().into_boxed_str()));
    }
    if let Some(cid) = obj.get("contentId").and_then(|v| v.as_str()) {
        params.insert("CONTENT_ID".into(), SfoValue::Str(cid.to_string().into_boxed_str()));
    }
    let app_ver = obj
        .get("contentVersion")
        .and_then(|v| v.as_str())
        .or_else(|| obj.get("version").and_then(|v| v.as_str()));
    if let Some(ver) = app_ver {
        params.insert("APP_VER".into(), SfoValue::Str(ver.to_string().into_boxed_str()));
    }
    if let Some(fw) = obj
        .get("requiredSystemSoftwareVersion")
        .and_then(|v| v.as_str())
    {
        params.insert(
            "SYSTEM_VER".into(),
            SfoValue::Str(format_ps5_fw(fw).into_boxed_str()),
        );
    }
    if let Some(cat) = obj.get("applicationCategoryType").and_then(|v| v.as_u64()) {
        let mapped = map_ps5_category(cat);
        let val = if mapped.is_empty() {
            cat.to_string()
        } else {
            mapped.to_string()
        };
        params.insert("CATEGORY".into(), SfoValue::Str(val.into_boxed_str()));
    }

    // Exiger au moins une clé d'identification PS5 pour éviter les faux positifs
    if !params.contains_key("TITLE_ID")
        && !params.contains_key("CONTENT_ID")
        && !params.contains_key("TITLE")
    {
        return Err(PKGError(
            "param.json parse error: missing titleId/contentId/localizedParameters.".into(),
        ));
    }

    // Conserver les autres champs scalaires utiles pour la table Parameters
    for (k, v) in obj {
        if matches!(v, JsonVal::Obj(_) | JsonVal::Arr(_)) {
            continue;
        }
        let key: Box<str> = k.clone().into_boxed_str();
        params.entry(key).or_insert_with(|| v.to_sfo_value());
    }
    if let Some(pubtools) = obj.get("pubtools").and_then(|v| v.as_obj()) {
        for (k, v) in pubtools {
            if !matches!(v, JsonVal::Obj(_) | JsonVal::Arr(_)) {
                let key = format!("pubtools.{k}").into_boxed_str();
                params.entry(key).or_insert_with(|| v.to_sfo_value());
            }
        }
    }

    Ok(params.into_iter().collect())
}

fn scan_param_json_slice(buf: &[u8]) -> Option<Vec<(Box<str>, SfoValue)>> {
    let markers: [&[u8]; 2] = [b"\"titleId\"", b"\"requiredSystemSoftwareVersion\""];
    for marker in markers {
        let mut search_from = 0usize;
        while search_from < buf.len() {
            let Some(rel) = buf[search_from..].windows(marker.len()).position(|w| w == marker) else {
                break;
            };
            let hit = search_from + rel;
            // Remonter vers le '{' de l'objet racine (max 4 Ko avant le marqueur)
            let back_start = hit.saturating_sub(4096);
            let mut brace_pos = hit;
            let mut attempts = 0usize;
            while brace_pos > back_start && attempts < 8 {
                if let Some(b_rel) = buf[back_start..brace_pos].iter().rposition(|&c| c == b'{') {
                    let start = back_start + b_rel;
                    let max_end = (start + 64 * 1024).min(buf.len());
                    if let Ok(params) = parse_param_json(&buf[start..max_end]) {
                        if find_param(&params, "TITLE_ID").is_some()
                            || find_param(&params, "CONTENT_ID").is_some()
                        {
                            return Some(params);
                        }
                    }
                    brace_pos = start;
                    attempts += 1;
                } else {
                    break;
                }
            }
            search_from = hit + marker.len();
        }
    }
    None
}

// ─── Lecteur exFAT (streaming fichier ou tranche mémoire) ────────────────────

enum ExFatSource<'a> {
    Slice(&'a [u8]),
    File { file: RefCell<File>, len: u64 },
}

impl<'a> ExFatSource<'a> {
    fn len(&self) -> u64 {
        match self {
            ExFatSource::Slice(b) => b.len() as u64,
            ExFatSource::File { len, .. } => *len,
        }
    }

    fn read_vec(&self, offset: u64, len: usize) -> Option<Vec<u8>> {
        let end = offset.checked_add(len as u64)?;
        if end > self.len() {
            return None;
        }
        match self {
            ExFatSource::Slice(b) => Some(b[offset as usize..end as usize].to_vec()),
            ExFatSource::File { file, .. } => {
                let mut f = file.borrow_mut();
                f.seek(SeekFrom::Start(offset)).ok()?;
                let mut buf = vec![0u8; len];
                f.read_exact(&mut buf).ok()?;
                Some(buf)
            }
        }
    }

    fn read_le32(&self, offset: u64) -> Option<u32> {
        let end = offset.checked_add(4)?;
        if end > self.len() {
            return None;
        }
        match self {
            ExFatSource::Slice(b) => le32(b, offset as usize),
            ExFatSource::File { file, .. } => {
                let mut f = file.borrow_mut();
                f.seek(SeekFrom::Start(offset)).ok()?;
                let mut buf = [0u8; 4];
                f.read_exact(&mut buf).ok()?;
                Some(u32::from_le_bytes(buf))
            }
        }
    }
}

pub struct ExFat<'a> {
    src: ExFatSource<'a>,
    cluster: u64,
    fat: u64,
    heap: u64,
    root: u32,
}

impl<'a> ExFat<'a> {
    pub fn new(b: &'a [u8]) -> Option<Self> {
        Self::from_source(ExFatSource::Slice(b))
    }

    fn from_file(file: File, len: u64) -> Option<Self> {
        Self::from_source(ExFatSource::File {
            file: RefCell::new(file),
            len,
        })
    }

    fn from_source(src: ExFatSource<'a>) -> Option<Self> {
        if src.len() < 512 {
            return None;
        }
        let boot = src.read_vec(0, 512)?;
        if boot.get(3..11)? != b"EXFAT   " {
            return None;
        }
        let sector_shift = *boot.get(108)? as u32;
        let cluster_shift = *boot.get(109)? as u32;
        if !(9..=12).contains(&sector_shift) || cluster_shift > 25 - sector_shift {
            return None;
        }
        let sector = 1u64 << sector_shift;
        let cluster = 1u64 << (sector_shift + cluster_shift);
        let fat = (le32(&boot, 80)? as u64).checked_mul(sector)?;
        let heap = (le32(&boot, 88)? as u64).checked_mul(sector)?;
        let root = le32(&boot, 96)?;
        if root < 2 {
            return None;
        }
        Some(Self {
            src,
            cluster,
            fat,
            heap,
            root,
        })
    }

    fn cluster_off(&self, c: u32) -> Option<u64> {
        if c < 2 {
            return None;
        }
        self.heap.checked_add((c as u64 - 2).checked_mul(self.cluster)?)
    }

    fn next(&self, c: u32) -> Option<u32> {
        let fat_entry = self.fat.checked_add((c as u64).checked_mul(4)?)?;
        let n = self.src.read_le32(fat_entry)?;
        if n < 2 || n >= 0xFFFFFFF8 {
            None
        } else {
            Some(n)
        }
    }

    fn read_dir_bytes(&self, first: u32, contiguous: bool) -> Option<Vec<u8>> {
        if first < 2 || self.cluster > 16 * 1024 * 1024 {
            return None;
        }
        let mut out = Vec::new();
        let mut c = first;
        let mut seen = 0usize;
        const MAX_DIR_BYTES: usize = 4 * 1024 * 1024;
        loop {
            let off = self.cluster_off(c)?;
            let chunk = self.src.read_vec(off, self.cluster as usize)?;
            out.extend_from_slice(&chunk);
            seen += 1;
            if seen > 64 || out.len() >= MAX_DIR_BYTES {
                break;
            }
            let nextc = if contiguous {
                c.checked_add(1)?
            } else {
                match self.next(c) {
                    Some(n) => n,
                    None => break,
                }
            };
            if nextc == c {
                break;
            }
            c = nextc;
        }
        Some(out)
    }

    fn read_chain(&self, first: u32, len: u64, contiguous: bool) -> Option<Vec<u8>> {
        if first < 2 || len > MAX_ICON_SIZE as u64 {
            return None;
        }
        let mut out = Vec::with_capacity(len as usize);
        let mut c = first;
        while (out.len() as u64) < len {
            let off = self.cluster_off(c)?;
            let take = (len - out.len() as u64).min(self.cluster) as usize;
            let chunk = self.src.read_vec(off, take)?;
            out.extend_from_slice(&chunk);
            if contiguous {
                c = c.checked_add(1)?;
            } else {
                match self.next(c) {
                    Some(n) => c = n,
                    None => break,
                }
            }
        }
        out.truncate(len as usize);
        if out.len() as u64 == len {
            Some(out)
        } else {
            None
        }
    }

    fn parse_name_entries(&self, data: &[u8], start: usize, count: usize) -> String {
        let mut name = String::new();
        for j in 0..count {
            let off = start + j * 32;
            if off + 32 > data.len() {
                break;
            }
            if data[off] != 0xC1 {
                break;
            }
            for k in 0..15 {
                let pos = off + 2 + k * 2;
                if pos + 2 > data.len() {
                    break;
                }
                let ch = u16::from_le_bytes([data[pos], data[pos + 1]]);
                if ch == 0 {
                    break;
                }
                if let Some(c) = char::from_u32(ch as u32) {
                    name.push(c);
                }
            }
        }
        name
    }

    fn find_in_dir(
        &self,
        dir_first: u32,
        dir_contiguous: bool,
        components: &[&str],
        recursive_target: Option<&str>,
        depth: usize,
    ) -> Option<Vec<u8>> {
        if depth > 3 {
            return None;
        }
        let data = self.read_dir_bytes(dir_first, dir_contiguous)?;
        let mut i = 0usize;
        while i + 32 <= data.len() {
            if data[i] == 0 {
                break;
            }
            if data[i] == 0x85 {
                let num_secondary = data[i + 1] as usize;
                if num_secondary == 0 || i + (num_secondary + 1) * 32 > data.len() {
                    i += 32;
                    continue;
                }
                let stream_off = i + 32;
                if data[stream_off] != 0xC0 {
                    i += (num_secondary + 1) * 32;
                    continue;
                }
                let no_fat = data[stream_off + 1] & 0x02 != 0;
                let first_cluster = u32::from_le_bytes(
                    data[stream_off + 20..stream_off + 24].try_into().ok()?,
                );
                let data_len = u64::from_le_bytes(
                    data[stream_off + 24..stream_off + 32].try_into().ok()?,
                );
                let attrs = u16::from_le_bytes(data[i + 4..i + 6].try_into().ok()?);
                let is_dir = attrs & 0x10 != 0;
                let name = self.parse_name_entries(
                    &data,
                    stream_off + 32,
                    num_secondary.saturating_sub(1),
                );

                if let Some(target_file) = recursive_target {
                    if name.eq_ignore_ascii_case(target_file) && !is_dir {
                        return self.read_chain(first_cluster, data_len, no_fat);
                    }
                    if is_dir && depth < 3 {
                        if let Some(found) = self.find_in_dir(
                            first_cluster,
                            no_fat,
                            &[],
                            Some(target_file),
                            depth + 1,
                        ) {
                            return Some(found);
                        }
                    }
                } else if !components.is_empty() && name.eq_ignore_ascii_case(components[0]) {
                    if components.len() == 1 && !is_dir {
                        return self.read_chain(first_cluster, data_len, no_fat);
                    }
                    if components.len() > 1 && is_dir {
                        return self.find_in_dir(
                            first_cluster,
                            no_fat,
                            &components[1..],
                            None,
                            depth + 1,
                        );
                    }
                }

                i += (num_secondary + 1) * 32;
            } else {
                i += 32;
            }
        }
        None
    }

    pub fn find_path(&self, components: &[&str]) -> Option<Vec<u8>> {
        if let Some(b) = self.find_in_dir(self.root, false, components, None, 0) {
            return Some(b);
        }
        self.find_in_dir(self.root, true, components, None, 0)
    }

    fn find_file_recursive(&self, file_name: &str) -> Option<Vec<u8>> {
        if let Some(b) = self.find_in_dir(self.root, false, &[], Some(file_name), 0) {
            return Some(b);
        }
        self.find_in_dir(self.root, true, &[], Some(file_name), 0)
    }

    pub fn find_param_sfo(&self) -> Option<Vec<u8>> {
        self.find_path(&["sce_sys", "param.sfo"])
            .or_else(|| self.find_file_recursive("param.sfo"))
    }

    pub fn find_param_json(&self) -> Option<Vec<u8>> {
        self.find_path(&["sce_sys", "param.json"])
            .or_else(|| self.find_file_recursive("param.json"))
    }
}

fn le32(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn extract_backport(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let Some(idx) = lower.find("backport") else {
        return String::new();
    };
    let rest = name[idx + "backport".len()..].trim_start();
    let bytes = rest.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_digit() {
        return String::new();
    }
    let mut end = 1usize;
    if bytes.get(1) == Some(&b'.') {
        end = 2;
        while end < bytes.len()
            && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_')
        {
            end += 1;
        }
        return rest[..end].to_string();
    }
    String::new()
}

fn hex_slice(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("flowpkg_test_{name}_{nanos}"))
    }

    fn build_cnt_with_param_json(content_id: &str, json: &[u8], entry_id: u32, entry_name: Option<&str>) -> Vec<u8> {
        let mut buf = vec![0u8; 0x200];
        buf[0..4].copy_from_slice(PKG_MAGIC);
        buf[4..6].copy_from_slice(&0x0001u16.to_be_bytes()); // FPKG revision
        let entries_count: u32 = if entry_name.is_some() { 2 } else { 1 };
        buf[0x0C..0x10].copy_from_slice(&entries_count.to_be_bytes());
        buf[0x10..0x14].copy_from_slice(&entries_count.to_be_bytes());
        let table_off: u32 = 0x100;
        buf[0x18..0x1C].copy_from_slice(&table_off.to_be_bytes());
        let cid_bytes = content_id.as_bytes();
        buf[0x40..0x40 + cid_bytes.len().min(36)].copy_from_slice(&cid_bytes[..cid_bytes.len().min(36)]);

        let data_off: u32 = 0x200;
        buf.extend_from_slice(json);

        let mut names_off = 0u32;
        let mut names_len = 0u32;
        let mut fname_off = 0u32;
        if let Some(name) = entry_name {
            names_off = buf.len() as u32;
            buf.push(0); // offset 0 = empty string
            fname_off = 1;
            buf.extend_from_slice(name.as_bytes());
            buf.push(0);
            names_len = (buf.len() as u32) - names_off;
        }

        // Write table entries
        let mut t = table_off as usize;
        if entry_name.is_some() {
            buf[t..t + 4].copy_from_slice(&ENTRY_ID_ENTRY_NAMES.to_be_bytes());
            buf[t + 16..t + 20].copy_from_slice(&names_off.to_be_bytes());
            buf[t + 20..t + 24].copy_from_slice(&names_len.to_be_bytes());
            t += 32;
        }
        buf[t..t + 4].copy_from_slice(&entry_id.to_be_bytes());
        buf[t + 4..t + 8].copy_from_slice(&fname_off.to_be_bytes());
        buf[t + 16..t + 20].copy_from_slice(&data_off.to_be_bytes());
        buf[t + 20..t + 24].copy_from_slice(&(json.len() as u32).to_be_bytes());
        buf
    }

    #[test]
    fn backport_extraction() {
        assert_eq!(extract_backport("Game BackPort 4.03.pkg"), "4.03");
        assert_eq!(extract_backport("foo_backport4.xx"), "4.xx");
        assert_eq!(extract_backport("no backport here"), "");
    }

    #[test]
    fn parse_ps5_param_json_fields() {
        let json = br#"{
            "applicationCategoryType": 0,
            "contentId": "UP9000-PPSA12345_00-SAMPLEGAME000001",
            "contentVersion": "01.002.000",
            "localizedParameters": {
                "defaultLanguage": "en-US",
                "en-US": { "titleName": "Sample PS5 Game" }
            },
            "requiredSystemSoftwareVersion": "0x0403000000000000",
            "titleId": "PPSA12345"
        }"#;
        let params = parse_param_json(json).unwrap();
        assert_eq!(find_param(&params, "TITLE").unwrap().to_string(), "Sample PS5 Game");
        assert_eq!(find_param(&params, "TITLE_ID").unwrap().to_string(), "PPSA12345");
        assert_eq!(find_param(&params, "APP_VER").unwrap().to_string(), "01.002.000");
        assert_eq!(find_param(&params, "SYSTEM_VER").unwrap().to_string(), "4.03");
        assert_eq!(find_param(&params, "CATEGORY").unwrap().to_string(), "gd");
    }

    #[test]
    fn parse_ps5_fih_pkg_with_embedded_cnt() {
        let json = br#"{
            "applicationCategoryType": 0,
            "contentId": "EP9000-PPSA99999_00-TESTFIH000000001",
            "contentVersion": "02.000.000",
            "localizedParameters": {
                "defaultLanguage": "fr-FR",
                "fr-FR": { "titleName": "Jeu PS5 Test" }
            },
            "requiredSystemSoftwareVersion": "0x0760000000000000",
            "titleId": "PPSA99999"
        }"#;
        let cnt = build_cnt_with_param_json("EP9000-PPSA99999_00-TESTFIH000000001", json, ENTRY_ID_PARAM_JSON, None);
        let cnt_offset: u64 = 0x1000;
        let mut fih = vec![0u8; cnt_offset as usize];
        fih[0..4].copy_from_slice(PS5_FIH_MAGIC);
        fih[0x05] = 0x00; // debug / FPKG
        fih[0x58..0x60].copy_from_slice(&cnt_offset.to_le_bytes());
        fih[0xA0..0xA8].copy_from_slice(&(cnt.len() as u64).to_le_bytes());
        fih.extend_from_slice(&cnt);

        let path = temp_path("ps5_fih.pkg");
        let mut f = File::create(&path).unwrap();
        f.write_all(&fih).unwrap();
        drop(f);

        let info = PKGParser::new().parse(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(info.platform.as_ref(), "PS5");
        assert_eq!(info.title.as_ref(), "Jeu PS5 Test");
        assert_eq!(info.content_id.as_ref(), "EP9000-PPSA99999_00-TESTFIH000000001");
        assert_eq!(info.region.as_ref(), "Europe (EU)");
        assert_eq!(info.app_version.as_ref(), "02.000.000");
        assert_eq!(info.firmware_version.as_ref(), "7.60");
        assert_eq!(info.category_name.as_ref(), "Game Data");
        assert!(info.is_fake_pkg);
    }

    #[test]
    fn parse_ps5_cnt_resolves_param_json_by_entry_name() {
        let json = br#"{"titleId":"PPSA01234","contentId":"JP0001-PPSA01234_00-NAMETEST00000001","localizedParameters":{"defaultLanguage":"en-US","en-US":{"titleName":"Named Entry Game"}}}"#;
        let cnt = build_cnt_with_param_json(
            "JP0001-PPSA01234_00-NAMETEST00000001",
            json,
            0x2050,
            Some("sce_sys/param.json"),
        );

        let path = temp_path("ps5_named.pkg");
        std::fs::write(&path, &cnt).unwrap();

        let info = PKGParser::new().parse(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(info.platform.as_ref(), "PS5");
        assert_eq!(info.title.as_ref(), "Named Entry Game");
        assert_eq!(info.region.as_ref(), "Japan (JP)");
    }

    #[test]
    fn parse_ps5_dump_dir_with_param_json() {
        let dir = temp_path("ps5_dump");
        let sce_sys = dir.join("sce_sys");
        std::fs::create_dir_all(&sce_sys).unwrap();
        let json = br#"{"titleId":"PPSA55555","contentId":"UP0001-PPSA55555_00-DUMPTEST00000001","contentVersion":"01.000.000","requiredSystemSoftwareVersion":"0x0500000000000000","localizedParameters":{"defaultLanguage":"en-US","en-US":{"titleName":"Dump PS5"}}}"#;
        std::fs::write(sce_sys.join("param.json"), json).unwrap();

        let info = PKGParser::new().parse(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(info.platform.as_ref(), "PS5");
        assert_eq!(info.title.as_ref(), "Dump PS5");
        assert_eq!(info.firmware_version.as_ref(), "5.00");
        assert_eq!(info.region.as_ref(), "USA (US)");
    }
}
