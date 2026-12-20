//! Parsing binaire des fichiers .pkg de la PlayStation 4.
//!
//! OPTIMISÉ : Utilise des lectures ciblées (seek + read) au lieu de charger
//! le fichier entier en mémoire. Les fichiers PKG peuvent faire 20-50 Go :
//! seuls les headers, la table d'entrées et les fichiers internes nécessaires
//! (param.sfo ~1 Ko, icon0.png ~50 Ko) sont lus.

use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::sfo_parser::{
    detect_region, find_param, get_category_name, SFOError, SFOParser, SfoValue,
};

// ─── Constantes ───────────────────────────────────────────────────────────────

const PKG_MAGIC: &[u8; 4] = b"\x7FCNT";

// IDs des entrées dans la table du PKG
const ENTRY_ID_PARAM_SFO: u32 = 0x1000;
const ENTRY_ID_ICON0_PNG: u32 = 0x1200;

// Limites défensives pour éviter toute allocation excessive sur fichier corrompu
const MAX_SFO_SIZE: u32 = 4 * 1024 * 1024;
const MAX_ICON_SIZE: u32 = 16 * 1024 * 1024;
const TABLE_CHUNK_ENTRIES: usize = 64;

// ─── Classes de données ──────────────────────────────────────────────────────

/// Représente une entrée dans la table des fichiers du PKG.
#[derive(Clone, Copy)]
struct PKGEntry {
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

    // Informations dérivées
    pub title: Box<str>,
    pub region: Box<str>,
    pub app_version: Box<str>,
    pub firmware_version: Box<str>,
    pub category: Box<str>,
    pub category_name: Box<str>,
    pub is_fake_pkg: bool, // FPKG ou PKG officiel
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

    /// Parse un fichier PKG par lectures ciblées (seek + read).
    pub fn parse(&self, filepath: impl AsRef<Path>) -> Result<PKGInfo, PKGError> {
        let mut f = File::open(filepath.as_ref())
            .map_err(|e| PKGError(format!("Unable to read file: {e}")))?;

        let file_size = f
            .seek(SeekFrom::End(0))
            .map_err(|e| PKGError(format!("Unable to read file: {e}")))?;
        f.seek(SeekFrom::Start(0))
            .map_err(|e| PKGError(format!("Unable to read file: {e}")))?;

        if file_size < 0x100 {
            return Err(PKGError("File too small to be a valid PKG.".into()));
        }

        self.parse_streaming(&mut f, file_size)
            .map_err(|e| match e {
                ReadOrPkgError::Read(io) => PKGError(format!("Unable to read file: {io}")),
                ReadOrPkgError::Pkg(p) => p,
            })
    }

    fn parse_streaming(&self, f: &mut File, file_size: u64) -> Result<PKGInfo, ReadOrPkgError> {
        let mut info = PKGInfo {
            file_size,
            ..Default::default()
        };

        // ── Header (lire seulement les 256 premiers octets sur la pile) ──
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

        // ── Détection FPKG (Fake PKG) ──
        // Les PKG retail ont revision 0x8000+, les FPKG typiquement 0x0001-0x0002
        let pkg_revision = u16_be(&header, 0x004);
        info.is_fake_pkg = (pkg_revision & 0x8000) == 0;

        // ── Lecture en flux de la table d'entrées (buffer fixe sur pile, 0 allocation tas) ──
        let mut table_offset = pkg_table_offset as u64;
        let mut entry_count = pkg_entry_count as usize;

        if table_offset == 0 || entry_count == 0 {
            table_offset = if file_size > 0x2B50 { 0x2B30 } else { 0 };
            entry_count = if pkg_file_count > 0 {
                pkg_file_count.min(50) as usize
            } else {
                50
            };
        }

        let max_entries_in_file = (file_size.saturating_sub(table_offset) / 32) as usize;
        let entries_to_scan = entry_count.min(max_entries_in_file);

        f.seek(SeekFrom::Start(table_offset))
            .map_err(ReadOrPkgError::Read)?;

        let mut sfo_entry: Option<PKGEntry> = None;
        let mut icon_entry: Option<PKGEntry> = None;
        let mut chunk_buf = [0u8; 32 * TABLE_CHUNK_ENTRIES];
        let mut remaining = entries_to_scan;

        while remaining > 0 {
            let batch = remaining.min(TABLE_CHUNK_ENTRIES);
            let bytes = batch * 32;
            f.read_exact(&mut chunk_buf[..bytes])
                .map_err(ReadOrPkgError::Read)?;

            for i in 0..batch {
                let pos = i * 32;
                let entry_id = u32_be(&chunk_buf, pos);
                if entry_id == ENTRY_ID_PARAM_SFO {
                    sfo_entry = Some(PKGEntry {
                        data_offset: u32_be(&chunk_buf, pos + 16),
                        data_size: u32_be(&chunk_buf, pos + 20),
                    });
                } else if entry_id == ENTRY_ID_ICON0_PNG {
                    icon_entry = Some(PKGEntry {
                        data_offset: u32_be(&chunk_buf, pos + 16),
                        data_size: u32_be(&chunk_buf, pos + 20),
                    });
                }

                // Dès qu'on a les deux, on arrête immédiatement
                if sfo_entry.is_some() && icon_entry.is_some() {
                    break;
                }
            }

            if sfo_entry.is_some() && icon_entry.is_some() {
                break;
            }
            remaining -= batch;
        }

        // ── Lire param.sfo (typiquement ~1 Ko) ──
        if let Some(sfo) = sfo_entry {
            if sfo.data_size > 0
                && sfo.data_size <= MAX_SFO_SIZE
                && sfo.data_offset as u64 + sfo.data_size as u64 <= file_size
            {
                f.seek(SeekFrom::Start(sfo.data_offset as u64))
                    .map_err(ReadOrPkgError::Read)?;
                let mut sfo_data = vec![0u8; sfo.data_size as usize];
                f.read_exact(&mut sfo_data).map_err(ReadOrPkgError::Read)?;

                info.sfo_params = self
                    .sfo_parser
                    .parse(&sfo_data)
                    .map_err(|e| ReadOrPkgError::Pkg(PKGError::from(e)))?;
                drop(sfo_data);

                info.title = param_str(&info.sfo_params, "TITLE")
                    .unwrap_or_else(|| "Unknown title".into());
                info.app_version = param_str(&info.sfo_params, "APP_VER").unwrap_or_default();
                info.category = param_str(&info.sfo_params, "CATEGORY").unwrap_or_default();
                info.category_name = get_category_name(&info.category).into_boxed_str();

                info.firmware_version =
                    param_str(&info.sfo_params, "SYSTEM_VER").unwrap_or_default();

                if let Some(cid) = param_str(&info.sfo_params, "CONTENT_ID") {
                    if !cid.is_empty() {
                        info.content_id = cid;
                    }
                }
            }
        }

        info.region = detect_region(&info.content_id).into_boxed_str();

        // ── Lire icon0.png (typiquement ~50 Ko) ──
        if let Some(icon) = icon_entry {
            if icon.data_size > 0
                && icon.data_size <= MAX_ICON_SIZE
                && icon.data_offset as u64 + icon.data_size as u64 <= file_size
            {
                f.seek(SeekFrom::Start(icon.data_offset as u64))
                    .map_err(ReadOrPkgError::Read)?;
                let mut icon_data = vec![0u8; icon.data_size as usize];
                f.read_exact(&mut icon_data).map_err(ReadOrPkgError::Read)?;
                info.icon_data = Some(icon_data);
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
    Read(std::io::Error),
    Pkg(PKGError),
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

fn hex_slice(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}
