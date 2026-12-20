//! Parsing du format binaire param.sfo (System File Object).
//!
//! Le fichier param.sfo contient les métadonnées d'un jeu ou d'une application PS4
//! sous forme de paires clé/valeur (ex: TITLE, CONTENT_ID, APP_VER...).
//!
//! Structure binaire :
//!   - Header (20 octets) : magic, version, offsets des tables clé/données, nb entrées
//!   - Index Table : une entrée par paramètre (16 octets chacune)
//!   - Key Table : chaînes de caractères null-terminated pour les noms de clés
//!   - Data Table : valeurs associées aux clés (chaînes UTF-8 ou entiers 32-bit)

use std::fmt;

// ─── Constantes ───────────────────────────────────────────────────────────────

const SFO_MAGIC: &[u8; 4] = b"\x00PSF"; // Magic bytes identifiant un fichier SFO
const SFO_HEADER_SIZE: usize = 20; // Taille du header en octets
const SFO_INDEX_ENTRY_SIZE: usize = 16; // Taille d'une entrée d'index

// Types de données SFO
const FMT_UTF8_SPECIAL: u16 = 0x0004; // Chaîne UTF-8 non null-terminated
const FMT_UTF8_STRING: u16 = 0x0204; // Chaîne UTF-8 null-terminated
const FMT_INT32: u16 = 0x0404; // Entier 32-bit little-endian

// ─── Erreur & valeur ──────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct SFOError(pub String);

impl fmt::Display for SFOError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for SFOError {}

/// Valeur décodée d'une entrée SFO (chaînes compactes sans capacité excédentaire).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SfoValue {
    Str(Box<str>),
    Int(u32),
    Hex(Box<str>),
}

impl fmt::Display for SfoValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SfoValue::Str(s) => f.write_str(s),
            SfoValue::Int(v) => write!(f, "{v}"),
            SfoValue::Hex(s) => f.write_str(s),
        }
    }
}

// ─── Parseur SFO ──────────────────────────────────────────────────────────────

pub struct SFOParser;

impl SFOParser {
    pub fn new() -> Self {
        Self
    }

    /// Parse les données binaires d'un fichier param.sfo et retourne les paires triées par clé.
    pub fn parse(&self, data: &[u8]) -> Result<Vec<(Box<str>, SfoValue)>, SFOError> {
        if data.len() < SFO_HEADER_SIZE {
            return Err(SFOError(
                "SFO file too small to contain a valid header.".into(),
            ));
        }

        // ── Lecture du header ──
        if &data[0..4] != SFO_MAGIC {
            return Err(SFOError(format!(
                "Invalid SFO magic: {} (expected: {})",
                hex_slice(&data[0..4]),
                hex_slice(SFO_MAGIC)
            )));
        }

        // Version (4 octets), offset table des clés (4), offset table des données (4),
        // nombre d'entrées (4)
        let _version = u32_le(data, 4)?;
        let key_table_offset = u32_le(data, 8)? as usize;
        let data_table_offset = u32_le(data, 12)? as usize;
        let num_entries = u32_le(data, 16)? as usize;

        // ── Validation basique ──
        if num_entries == 0 {
            return Ok(Vec::new());
        }

        let index_table_offset = SFO_HEADER_SIZE;
        let table_bytes = num_entries
            .checked_mul(SFO_INDEX_ENTRY_SIZE)
            .ok_or_else(|| SFOError("Invalid SFO entry count.".into()))?;
        let required_size = index_table_offset
            .checked_add(table_bytes)
            .ok_or_else(|| SFOError("Invalid SFO header size.".into()))?;
        if data.len() < required_size {
            return Err(SFOError(format!(
                "Truncated SFO file: {} bytes (minimum required: {})",
                data.len(),
                required_size
            )));
        }

        // ── Lecture des entrées ──
        let mut result: Vec<(Box<str>, SfoValue)> = Vec::with_capacity(num_entries);

        for i in 0..num_entries {
            let entry_offset = index_table_offset + i * SFO_INDEX_ENTRY_SIZE;

            // Chaque entrée d'index : key_offset (2), fmt (2), data_len (4),
            // data_max_len (4), data_offset (4)
            let key_offset = u16_le(data, entry_offset)? as usize;
            let fmt = u16_le(data, entry_offset + 2)?;
            let data_len = u32_le(data, entry_offset + 4)? as usize;
            let _data_max_len = u32_le(data, entry_offset + 8)?;
            let data_offset = u32_le(data, entry_offset + 12)? as usize;

            // ── Extraction de la clé ──
            let key_start = key_table_offset
                .checked_add(key_offset)
                .ok_or_else(|| SFOError("Invalid key offset.".into()))?;
            if key_start > data.len() {
                return Err(SFOError(format!(
                    "Invalid key offset: {key_start} (file size: {})",
                    data.len()
                )));
            }
            let key_end = data[key_start..]
                .iter()
                .position(|&b| b == 0)
                .map(|p| key_start + p)
                .ok_or_else(|| SFOError("Unterminated key string.".into()))?;
            let key: Box<str> = String::from_utf8_lossy(&data[key_start..key_end])
                .into_owned()
                .into_boxed_str();

            // ── Extraction de la valeur ──
            let value_start = data_table_offset
                .checked_add(data_offset)
                .ok_or_else(|| SFOError("Invalid data offset.".into()))?;
            let value_end = value_start
                .checked_add(data_len)
                .ok_or_else(|| SFOError("Invalid data size.".into()))?;

            if value_end > data.len() {
                return Err(SFOError(format!(
                    "Truncated data for key '{key}' (offset: {value_start}, size: {data_len})"
                )));
            }

            let raw_value = &data[value_start..value_end];
            let value = decode_value(raw_value, fmt, &key);

            result.push((key, value));
        }

        result.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Ok(result)
    }
}

/// Recherche binaire d'un paramètre dans la table triée.
pub fn find_param<'a>(params: &'a [(Box<str>, SfoValue)], key: &str) -> Option<&'a SfoValue> {
    params
        .binary_search_by(|(k, _)| k.as_ref().cmp(key))
        .ok()
        .map(|idx| &params[idx].1)
}

impl Default for SFOParser {
    fn default() -> Self {
        Self::new()
    }
}

/// Décode une valeur brute selon son format SFO.
fn decode_value(raw: &[u8], fmt: u16, key: &str) -> SfoValue {
    if fmt == FMT_INT32 {
        if raw.len() >= 4 {
            let value = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
            // Formatage spécial pour SYSTEM_VER (version firmware)
            if key == "SYSTEM_VER" {
                return SfoValue::Str(format_firmware_version(value).into_boxed_str());
            }
            return SfoValue::Int(value);
        }
        return SfoValue::Int(0);
    } else if fmt == FMT_UTF8_STRING || fmt == FMT_UTF8_SPECIAL {
        // Suppression des null bytes de fin
        let end = raw
            .iter()
            .rposition(|&b| b != 0)
            .map(|p| p + 1)
            .unwrap_or(0);
        return SfoValue::Str(
            String::from_utf8_lossy(&raw[..end])
                .into_owned()
                .into_boxed_str(),
        );
    }

    // Format inconnu : retour en hexadécimal
    SfoValue::Hex(hex_slice(raw).into_boxed_str())
}

/// Formate un entier SYSTEM_VER en chaîne de version firmware lisible.
/// Ex: 0x05050000 → "5.050"
fn format_firmware_version(version_int: u32) -> String {
    if version_int == 0 {
        return "0.000".into();
    }
    let major = (version_int >> 24) & 0xFF;
    let minor = (version_int >> 16) & 0xFF;
    let patch = (version_int >> 8) & 0xFF;
    format!("{major}.{minor:02}{patch}")
}

// ─── Fonctions utilitaires ────────────────────────────────────────────────────

/// Détecte la région du jeu à partir du Content ID.
pub fn detect_region(content_id: &str) -> String {
    if content_id.len() < 2 {
        return "Unknown".into();
    }
    let prefix = content_id
        .get(..2)
        .unwrap_or("")
        .to_ascii_uppercase();
    let region = match prefix.as_str() {
        "EP" => "Europe (EU)",
        "UP" => "USA (US)",
        "JP" => "Japan (JP)",
        "HP" => "Asia (HK)",
        "KP" => "Korea (KR)",
        "IP" => "Internal",
        _ => return format!("Unknown ({prefix})"),
    };
    region.into()
}

/// Convertit le code de catégorie SFO en nom lisible.
pub fn get_category_name(category: &str) -> String {
    let name = match category {
        "gd" => "Game Data",
        "gp" => "Game Patch",
        "ac" => "Additional Content (DLC)",
        "al" => "Application",
        "gpc" => "Game Patch (Cumulative)",
        "gdk" => "Game Data (Dev Kit)",
        "gdl" => "Game Data (Free Location)",
        "gda" => "System Application",
        "gdb" => "System Application (Big)",
        _ => return format!("Unknown ({category})"),
    };
    name.into()
}

// ─── Helpers binaires ─────────────────────────────────────────────────────────

fn u16_le(data: &[u8], offset: usize) -> Result<u16, SFOError> {
    data.get(offset..offset + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .ok_or_else(|| SFOError("Unexpected end of SFO data.".into()))
}

fn u32_le(data: &[u8], offset: usize) -> Result<u32, SFOError> {
    data.get(offset..offset + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| SFOError("Unexpected end of SFO data.".into()))
}

fn hex_slice(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}
