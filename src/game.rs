//! Reconnaissance des fichiers de jeu de toutes les plateformes.
//!
//! La détection se fait sur le contenu (signatures et en-têtes). Les PKG PS4/PS5
//! restent traités par `pkg_parser`. Rien n'est déchiffré : pour les formats
//! chiffrés, seules les données lisibles et le nom du fichier sont utilisés.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::pkg_parser::{format_file_size, PKGError, PKGInfo, PKGParser};
use crate::platform::Platform;
use crate::sfo_parser::{SFOParser, SfoValue};
use crate::source::*;

type Details = Vec<(Box<str>, Box<str>)>;

const MAX_ROM: u64 = 256 << 20;
const MAX_ICON: usize = 8 << 20;

/// Extensions proposées dans la boîte de dialogue (la détection les ignore).
pub const EXTENSIONS: &[&str] = &[
    "pkg", "ffpkg", "exfat", "zst", "iso", "bin", "cue", "img", "chd", "cso", "pbp", "nes", "fds",
    "sfc", "smc", "n64", "z64", "v64", "gb", "gbc", "gba", "nds", "dsi", "gcm", "wbfs", "rvz",
    "wia", "ciso", "wad", "wud", "wux", "wua", "rpx", "nsp", "nsz", "xci", "xcz", "nro", "xbe",
    "xex", "xvc", "msixvc", "msix", "appx", "zip",
];

/// Données extraites d'un jeu avant conversion en `PKGInfo`.
struct Game {
    platform: Platform,
    title: String,
    id: String,
    region: String,
    version: String,
    format: String,
    kind: String,
    details: Details,
    icon: Option<Vec<u8>>,
    params: Vec<(Box<str>, SfoValue)>,
}

impl Game {
    fn new(platform: Platform, format: impl Into<String>) -> Self {
        Self {
            platform,
            title: String::new(),
            id: String::new(),
            region: String::new(),
            version: String::new(),
            format: format.into(),
            kind: "Game".into(),
            details: Vec::new(),
            icon: None,
            params: Vec::new(),
        }
    }
    fn add(&mut self, key: &str, val: impl ToString) {
        let val = val.to_string();
        if !val.trim().is_empty() {
            self.details.push((key.into(), val.trim().into()));
        }
    }
}

/// Analyse un fichier ou un dossier de jeu, quelle que soit sa plateforme.
pub fn load(path: &Path) -> Result<PKGInfo, PKGError> {
    let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if path.is_dir() {
        return match parse_dir(path) {
            Some(g) => Ok(finish(g, &name, dir_size(path))),
            None => PKGParser::new().parse(path).map(|i| finish_pkg(i, &name)).map_err(|_| {
                PKGError("No game found in this folder (expected a PS3, PS4, PS5 or Wii U dump).".into())
            }),
        };
    }

    // Une feuille CUE désigne l'image à lire
    if ext_of(&name) == "cue" {
        let bin = cue_target(path)
            .ok_or_else(|| PKGError("The .bin file listed in this CUE sheet was not found.".into()))?;
        let size = std::fs::metadata(&bin).map(|m| m.len()).unwrap_or(0);
        let mut src = open(&bin)?;
        let g = identify(src.as_mut(), &name).ok_or_else(unknown)?;
        return Ok(finish(g, &name, size));
    }

    let mut src = open(path)?;
    let size = src.len();
    let head = src.bytes(0, size.min(16) as usize).unwrap_or_default();
    let ps_native = head.starts_with(b"\x7FCNT")
        || head.starts_with(b"\x7FFIH")
        || head.starts_with(&[0x28, 0xB5, 0x2F, 0xFD])
        || head.get(3..11) == Some(b"EXFAT   ");
    if ps_native {
        return PKGParser::new().parse(path).map(|i| finish_pkg(i, &name));
    }
    if head.starts_with(b"PK\x03\x04") {
        return parse_zip(path).map(|(g, n)| {
            let mut info = finish(g, &n, size);
            info.file_name = name.as_str().into();
            info
        });
    }
    if head.starts_with(b"MComprHD") {
        let mut chd = File::open(path)
            .ok()
            .and_then(ChdSource::new)
            .ok_or_else(|| PKGError("Unable to read this CHD image.".into()))?;
        let mut g = identify(&mut chd, &name).ok_or_else(unknown)?;
        g.format = "CHD".into();
        g.add("Uncompressed size", format_file_size(chd.len()));
        return Ok(finish(g, &name, size));
    }
    if let Some(g) = identify(src.as_mut(), &name) {
        return Ok(finish(g, &name, size));
    }
    if head.starts_with(b"CISO") {
        if let Ok(mut cso) = CsoSource::new(src) {
            if let Some(mut g) = identify(&mut cso, &name) {
                g.format = "CSO".into();
                g.add("Uncompressed size", format_file_size(cso.len()));
                return Ok(finish(g, &name, size));
            }
        }
        return Err(unknown());
    }
    // Autres conteneurs PlayStation : scan historique de param.sfo / param.json
    if matches!(ext_of(&name).as_str(), "pkg" | "ffpkg" | "exfat" | "zst" | "tar") {
        return PKGParser::new().parse(path).map(|i| finish_pkg(i, &name));
    }
    Err(unknown())
}

fn unknown() -> PKGError {
    PKGError("This file was not recognized as a game from a supported platform. If it is a .7z or .rar archive, extract it first.".into())
}

fn open(path: &Path) -> Result<Box<dyn Source>, PKGError> {
    File::open(path)
        .and_then(FileSource::new)
        .map(|s| Box::new(s) as Box<dyn Source>)
        .map_err(|e| PKGError(format!("Unable to read file: {e}")))
}

// ─── Conversion en PKGInfo ───────────────────────────────────────────────────

fn finish(mut g: Game, name: &str, size: u64) -> PKGInfo {
    let tags = name_tags(name);
    let from_name = clean_name(name);
    let internal = g.title.trim().to_string();
    // Les vieux en-têtes tronquent les titres : le nom du fichier est plus lisible
    let prefer_name = matches!(
        g.platform,
        Platform::Nes | Platform::Snes | Platform::N64 | Platform::Gb | Platform::Gbc | Platform::Gba
    );
    let title = if internal.is_empty() || (prefer_name && !from_name.is_empty()) {
        from_name
    } else {
        internal.clone()
    };
    if g.region.is_empty() {
        g.region = region_from_tags(&tags).unwrap_or_default().into();
    }
    if !internal.is_empty() && internal != title {
        g.details.insert(0, ("Internal title".into(), internal.into()));
    }
    let mut details: Details = vec![("Title".into(), title.as_str().into())];
    for (k, v) in [
        ("Platform", g.platform.name()),
        ("Game ID", g.id.as_str()),
        ("Region", g.region.as_str()),
        ("Version", g.version.as_str()),
        ("Type", g.kind.as_str()),
    ] {
        if !v.is_empty() {
            details.push((k.into(), v.into()));
        }
    }
    details.append(&mut g.details);
    if !tags.is_empty() {
        details.push(("File name tags".into(), tags.join(", ").into()));
    }
    details.push(("Format".into(), g.format.as_str().into()));
    details.push(("Size".into(), format_file_size(size).into()));
    details.push(("File".into(), name.into()));

    PKGInfo {
        content_id: g.id.into(),
        file_size: size,
        sfo_params: g.params,
        icon_data: g.icon,
        platform: g.platform.code().into(),
        title: title.into(),
        region: g.region.into(),
        app_version: g.version.into(),
        category_name: g.kind.into(),
        file_name: name.into(),
        format: g.format.into(),
        details,
        ..Default::default()
    }
}

/// Complète les informations d'un PKG PS4/PS5 pour l'affichage.
fn finish_pkg(mut i: PKGInfo, name: &str) -> PKGInfo {
    let param = |k: &str| {
        i.sfo_params.iter().find(|(n, _)| &**n == k).map(|(_, v)| v.to_string()).unwrap_or_default()
    };
    if i.title.is_empty() || &*i.title == "Unknown title" {
        let n = clean_name(name);
        if !n.is_empty() {
            i.title = n.into();
        }
    }
    let format = match name.rsplit_once('.') {
        Some((_, e)) if e.len() <= 5 => e.to_ascii_uppercase(),
        _ => "Folder".into(),
    };
    let platform = Platform::from_code(&i.platform).map(|p| p.name()).unwrap_or(&i.platform);
    let package = if i.is_fake_pkg { "FPKG" } else { "Retail" };
    let category = if i.category_name.is_empty() { &i.category } else { &i.category_name };
    let mut d: Details = Vec::new();
    for (k, v) in [
        ("Title", i.title.to_string()),
        ("Platform", platform.to_string()),
        ("Title ID", param("TITLE_ID")),
        ("Content ID", i.content_id.to_string()),
        ("Region", i.region.to_string()),
        ("App version", i.app_version.to_string()),
        ("Master version", param("VERSION")),
        ("Required firmware", i.firmware_version.to_string()),
        ("Backport", i.backport.to_string()),
        ("Type", category.to_string()),
        ("Package", if format == "PKG" { package.into() } else { String::new() }),
        ("Format", format.clone()),
        ("Size", format_file_size(i.file_size)),
        ("File", name.to_string()),
    ] {
        if !v.is_empty() {
            d.push((k.into(), v.into()));
        }
    }
    i.details = d;
    i.format = format.into();
    i.file_name = name.into();
    i
}

// ─── Nom de fichier ──────────────────────────────────────────────────────────

fn ext_of(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

fn stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.len() <= 6 && !e.contains([' ', ')', ']']) => s,
        _ => name,
    }
}

/// « Zelda (USA) [!].sfc » → « Zelda ».
fn clean_name(name: &str) -> String {
    let mut out = String::new();
    let mut depth = 0i32;
    for ch in stem(name).chars() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            '_' if depth == 0 => out.push(' '),
            c if depth == 0 => out.push(c),
            _ => {}
        }
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if out.is_empty() { stem(name).to_string() } else { out }
}

fn name_tags(name: &str) -> Vec<String> {
    let mut tags = Vec::new();
    let mut rest = stem(name);
    while let Some(a) = rest.find(['(', '[']) {
        let Some(len) = rest[a + 1..].find([')', ']']) else { break };
        let t = rest[a + 1..a + 1 + len].trim();
        if !t.is_empty() {
            tags.push(t.to_string());
        }
        rest = &rest[a + 2 + len..];
    }
    tags
}

fn region_from_tags(tags: &[String]) -> Option<&'static str> {
    const R: &[(&str, &str)] = &[
        ("world", "World"), ("usa", "USA"), ("u", "USA"), ("europe", "Europe"), ("e", "Europe"),
        ("japan", "Japan"), ("j", "Japan"), ("france", "France"), ("germany", "Germany"),
        ("spain", "Spain"), ("italy", "Italy"), ("korea", "Korea"), ("china", "China"),
        ("asia", "Asia"), ("australia", "Australia"), ("brazil", "Brazil"),
    ];
    tags.iter().flat_map(|t| t.split(',')).find_map(|t| {
        let t = t.trim().to_ascii_lowercase();
        R.iter().find(|(k, _)| *k == t).map(|(_, v)| *v)
    })
}

/// Texte ASCII/Latin d'un champ d'en-tête, sans remplissage.
fn text(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    let s: String = b[..end].iter().map(|&c| if (32..127).contains(&c) || c >= 0xA0 { c as char } else { ' ' }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn utf16(b: &[u8], big: bool) -> String {
    let u: Vec<u16> = b
        .chunks_exact(2)
        .map(|c| if big { u16::from_be_bytes([c[0], c[1]]) } else { u16::from_le_bytes([c[0], c[1]]) })
        .take_while(|&c| c != 0)
        .collect();
    String::from_utf16_lossy(&u).trim().to_string()
}

fn is_code(b: &[u8]) -> bool {
    !b.is_empty() && b.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

// ─── Aiguillage ──────────────────────────────────────────────────────────────

fn identify(src: &mut dyn Source, name: &str) -> Option<Game> {
    let len = src.len();
    let mut h = src.bytes(0, len.min(0x400) as usize)?;
    h.resize(0x400, 0); // les en-têtes tronqués se lisent comme des zéros
    let ext = ext_of(name);

    if h.starts_with(b"\x7FPKG") { return ps3_pkg(&h); }
    if h.starts_with(b"\0PBP") { return pbp(src, &h); }
    if h.starts_with(b"NES\x1A") { return Some(nes(&h)); }
    if h.starts_with(b"FDS\x1A") || h.get(1..15) == Some(b"*NINTENDO-HVC*") { return Some(fds(&h)); }
    if h.starts_with(b"XBEH") { return xbe(&src.bytes(0, len.min(0x4000) as usize)?, "XBE"); }
    if h.starts_with(b"XEX2") { return xex(&src.bytes(0, len.min(0x10000) as usize)?, "XEX"); }
    if h.starts_with(b"CON ") || h.starts_with(b"LIVE") || h.starts_with(b"PIRS") { return stfs(src); }
    if h.get(0x200..0x208) == Some(b"msft-xvd") { return Some(xvd(&h)); }
    if h.starts_with(b"PFS0") { return nsp(src, name); }
    if h.get(0x100..0x104) == Some(b"HEAD") { return xci(src, 0, name); }
    if h.get(0x10..0x14) == Some(b"NRO0") { return Some(nro(src)); }
    if h.starts_with(b"WUP-") { return Some(wiiu_disc(&h, "WUD")); }
    if h.starts_with(b"WUX0") { return wux(src, &h); }
    if h.starts_with(b"\x7FELF") && h.get(7..9) == Some(&[0xCA, 0xFE]) {
        let mut g = Game::new(Platform::WiiU, "RPX");
        g.kind = "Executable".into();
        return Some(g);
    }
    if len > 0x100 && src.bytes(len - 4, 4)? == [0x61, 0xBF, 0x3A, 0x01] {
        return Some(Game::new(Platform::WiiU, "WUA"));
    }
    if h.starts_with(b"RVZ\x01") || h.starts_with(b"WIA\x01") {
        let mut g = nintendo_disc(src, 0x58, if h[0] == b'R' { "RVZ" } else { "WIA" })?;
        g.add("Uncompressed size", format_file_size(be64(&h, 0x24)));
        return Some(g);
    }
    if h.starts_with(b"WBFS") {
        let shift = h[8] as u32;
        return (9..16).contains(&shift).then(|| nintendo_disc(src, 1 << shift, "WBFS")).flatten();
    }
    if h.starts_with(b"CISO") {
        return nintendo_disc(src, 0x8000, "CISO");
    }
    if h.starts_with(&[0, 0, 0, 0x20]) && matches!(h.get(4..6), Some(b"Is" | b"ib")) { return wad(src, &h); }
    if let Some(g) = nintendo_disc(src, 0, if ext == "gcm" { "GCM" } else { "ISO" }) { return Some(g); }
    if let Some(g) = saturn(&h) { return Some(g); }
    if let Some(g) = n64(&h) { return Some(g); }
    if let Some(g) = iso(src) { return Some(g); }
    if let Some(g) = xbox_iso(src) { return Some(g); }
    if let Some(g) = gba(&h, len) { return Some(g); }
    if let Some(g) = nds(src, &h) { return Some(g); }
    if let Some(g) = gb(&h, len, &ext) { return Some(g); }
    if len > 0x2000 && src.bytes(0x1100, 4).as_deref() == Some(b"HEAD") { return xci(src, 0x1000, name); }
    snes(src, &ext)
}

// ─── Sony ────────────────────────────────────────────────────────────────────

/// Région d'après la 3ᵉ lettre d'un numéro de série (SLES, BLUS, ULJM…).
fn sony_region(serial: &str) -> &'static str {
    match serial.as_bytes().get(2) {
        Some(b'E') => "Europe",
        Some(b'U') => "USA",
        Some(b'P' | b'J') => "Japan",
        Some(b'K') => "Korea",
        Some(b'A' | b'H') => "Asia",
        _ => "",
    }
}

fn iso(src: &mut dyn Source) -> Option<Game> {
    let lay = detect_iso(src)?;
    let format = if lay.stride == 2048 { "ISO" } else { "BIN (raw CD image)" };
    let mut fs = Iso::new(src, lay);

    if let Some(sfo) = fs.file("PS3_GAME/PARAM.SFO", 1 << 20) {
        let icon = fs.file("PS3_GAME/ICON0.PNG", MAX_ICON);
        return sfo_game(Platform::Ps3, "ISO", &sfo, icon);
    }
    if let Some(sfo) = fs.file("PSP_GAME/PARAM.SFO", 1 << 20) {
        let icon = fs.file("PSP_GAME/ICON0.PNG", MAX_ICON);
        return sfo_game(Platform::Psp, "ISO", &sfo, icon);
    }

    let pvd = fs.sectors(16, 2048)?;
    let volume = text(&pvd[40..72]);
    let date = text(&pvd[813..821]);
    let date = if date.len() == 8 && date.bytes().all(|c| c.is_ascii_digit()) && !date.starts_with('0') {
        format!("{}-{}-{}", &date[..4], &date[4..6], &date[6..])
    } else {
        String::new()
    };
    let cnf = fs.file("SYSTEM.CNF", 1 << 16);
    let mut g;
    if let Some(cnf) = cnf {
        let cnf = String::from_utf8_lossy(&cnf).into_owned();
        let get = |key: &str| {
            cnf.lines().find_map(|l| {
                let (k, v) = l.split_once('=')?;
                k.trim().eq_ignore_ascii_case(key).then(|| v.trim().to_string())
            })
        };
        let (platform, boot) = match (get("BOOT2"), get("BOOT")) {
            (Some(b), _) => (Platform::Ps2, b),
            (_, Some(b)) => (Platform::Ps1, b),
            _ => return None,
        };
        g = Game::new(platform, format);
        let exe = boot.rsplit(['\\', '/', ':']).next().unwrap_or("");
        let exe = exe.split([';', ' ']).next().unwrap_or("");
        // SLUS_012.34 → SLUS-01234
        let serial: String = exe.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        if serial.len() == 9 && serial.is_char_boundary(4) && serial[4..].bytes().all(|c| c.is_ascii_digit()) {
            g.id = format!("{}-{}", &serial[..4], &serial[4..]).to_ascii_uppercase();
            g.region = sony_region(&g.id).into();
        }
        g.version = get("VER").unwrap_or_default();
        g.add("Video mode", get("VMODE").unwrap_or_default());
        g.add("Executable", exe);
    } else if fs.file("PSX.EXE", 16 << 20).is_some() || &pvd[8..19] == b"PLAYSTATION" {
        g = Game::new(Platform::Ps1, format);
    } else {
        return None;
    }
    g.add("Volume", volume);
    g.add("Mastered", date);
    Some(g)
}

fn sfo_game(platform: Platform, format: &str, sfo: &[u8], icon: Option<Vec<u8>>) -> Option<Game> {
    let params = SFOParser::new().parse(sfo).ok()?;
    let get = |k: &str| params.iter().find(|(n, _)| &**n == k).map(|(_, v)| v.to_string()).unwrap_or_default();
    let mut g = Game::new(platform, format);
    g.title = get("TITLE").split_whitespace().collect::<Vec<_>>().join(" ");
    g.id = [get("TITLE_ID"), get("DISC_ID")].into_iter().find(|s| !s.is_empty()).unwrap_or_default();
    g.region = sony_region(&g.id).into();
    g.version = [get("APP_VER"), get("DISC_VERSION"), get("VERSION")]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    let category = get("CATEGORY");
    g.kind = match category.as_str() {
        "DG" | "UG" => "Disc Game",
        "HG" | "EG" => "Digital Game",
        "GD" | "PG" => "Game Update",
        "MG" => "Memory Stick Game",
        "ME" | "1P" => "PS1 Classic",
        "2P" => "PS2 Classic",
        "MN" | "PE" => "Mini",
        "" => "Game",
        other => other,
    }
    .into();
    let fw = [get("PS3_SYSTEM_VER"), get("PSP_SYSTEM_VER")].concat();
    g.add("Required firmware", fw.trim_start_matches('0'));
    g.icon = icon.filter(|i| i.starts_with(b"\x89PNG"));
    g.params = params;
    Some(g)
}

fn ps3_pkg(h: &[u8]) -> Option<Game> {
    // Type 1 : PS3. Type 2 : PSP / PS Vita. Le contenu est chiffré.
    let platform = match be16(h, 6) {
        1 => Platform::Ps3,
        2 => Platform::Psp,
        _ => return None,
    };
    let mut g = Game::new(platform, "PKG");
    let content_id = text(h.get(0x30..0x60)?);
    g.id = content_id.get(7..16).unwrap_or("").to_string();
    g.region = sony_region(&g.id).into();
    g.kind = "Package".into();
    g.add("Content ID", content_id);
    g.add("Signature", if be16(h, 4) & 0x8000 != 0 { "Retail" } else { "Debug" });
    g.add("Items", be32(h, 0x14));
    Some(g)
}

fn pbp(src: &mut dyn Source, h: &[u8]) -> Option<Game> {
    let part = |src: &mut dyn Source, i: usize| {
        let (a, b) = (le32(h, 8 + i * 4), le32(h, 12 + i * 4));
        let n = b.checked_sub(a)? as usize;
        (n > 0 && n <= MAX_ICON).then(|| src.bytes(a as u64, n)).flatten()
    };
    let sfo = part(src, 0)?;
    let icon = part(src, 1);
    let mut g = sfo_game(Platform::Psp, "PBP", &sfo, icon)?;
    if g.kind == "PS1 Classic" {
        g.platform = Platform::Ps1;
    }
    Some(g)
}

// ─── Nintendo : cartouches ───────────────────────────────────────────────────

fn nes(h: &[u8]) -> Game {
    let v2 = h[7] & 0x0C == 0x08;
    let mut g = Game::new(Platform::Nes, if v2 { "NES 2.0" } else { "iNES" });
    let mut mapper = (h[6] >> 4) as u32 | (h[7] & 0xF0) as u32;
    if v2 {
        mapper |= ((h[8] & 0x0F) as u32) << 8;
        g.region = ["USA / Japan (NTSC)", "Europe (PAL)", "Multi-region", "Dendy"][(h[12] & 3) as usize].into();
    }
    g.add("Mapper", mapper);
    g.add("PRG ROM", format!("{} KB", h[4] as u32 * 16));
    g.add("CHR ROM", if h[5] == 0 { "None (CHR RAM)".into() } else { format!("{} KB", h[5] as u32 * 8) });
    g.add("Mirroring", match h[6] & 9 { 0 => "Horizontal", 1 => "Vertical", _ => "Four-screen" });
    g.add("Battery save", yes_no(h[6] & 2 != 0));
    g.add("Trainer", yes_no(h[6] & 4 != 0));
    g
}

fn fds(h: &[u8]) -> Game {
    let mut g = Game::new(Platform::Nes, "FDS");
    let d = if h[0] == b'F' { &h[16..] } else { h };
    g.id = text(&d[0x10..0x13]);
    g.kind = "Famicom Disk".into();
    g.region = "Japan".into();
    if h[0] == b'F' {
        g.add("Disk sides", h[4]);
    }
    g
}

fn yes_no(b: bool) -> &'static str {
    if b { "Yes" } else { "No" }
}

fn snes(src: &mut dyn Source, ext: &str) -> Option<Game> {
    let len = src.len();
    let known = matches!(ext, "sfc" | "smc" | "swc" | "fig");
    if !(0x8000..=16 << 20).contains(&len) {
        return None;
    }
    let copier = if len % 1024 == 512 { 512 } else { 0 };
    for (loc, mode) in [(0x7FC0u64, "LoROM"), (0xFFC0, "HiROM"), (0x40_FFC0, "ExHiROM")] {
        let Some(h) = src.bytes(copier + loc, 0x20) else { continue };
        let hi = h[0x15] & 1 == 1;
        if h[0x15] & 0xE0 != 0x20
            || hi == (mode == "LoROM")
            || le16(&h, 0x1C) ^ le16(&h, 0x1E) != 0xFFFF
            || h[..21].iter().any(|&c| c < 0x20 && c != 0)
        {
            continue;
        }
        let mut g = Game::new(Platform::Snes, if copier > 0 { "SMC (copier header)" } else { "SFC" });
        g.title = text(&h[..21]);
        g.region = match h[0x19] {
            0 => "Japan",
            1 => "USA",
            2..=12 => "Europe",
            13 => "Korea",
            15 => "Canada",
            16 => "Brazil",
            17 => "Australia",
            _ => "",
        }
        .into();
        g.version = format!("1.{}", h[0x1B]);
        g.add("Mapping", format!("{mode}{}", if h[0x15] & 0x10 != 0 { " / FastROM" } else { "" }));
        if (5..=14).contains(&h[0x17]) {
            g.add("ROM size", format!("{} KB", 1u32 << h[0x17]));
        }
        g.add("Save RAM", if (1..=10).contains(&h[0x18]) { format!("{} KB", 1u32 << h[0x18]) } else { "None".into() });
        g.add("Checksum", format!("0x{:04X}", le16(&h, 0x1E)));
        return Some(g);
    }
    known.then(|| Game::new(Platform::Snes, ext.to_ascii_uppercase()))
}

fn n64(h: &[u8]) -> Option<Game> {
    let (format, h) = match h.get(..4)? {
        [0x80, 0x37, _, _] => ("Z64 (big-endian)", h.to_vec()),
        [0x37, 0x80, _, _] => ("V64 (byte-swapped)", h.chunks_exact(2).flat_map(|c| [c[1], c[0]]).collect()),
        [_, _, 0x37, 0x80] => ("N64 (little-endian)", h.chunks_exact(4).flat_map(|c| [c[3], c[2], c[1], c[0]]).collect()),
        _ => return None,
    };
    let mut g = Game::new(Platform::N64, format);
    g.title = text(h.get(0x20..0x34)?);
    let code = h.get(0x3B..0x3F)?;
    if is_code(code) {
        g.id = format!("NUS-{}", text(code));
        g.region = nintendo_region(code[3]).into();
    }
    g.version = format!("1.{}", h[0x3F]);
    g.add("CRC", format!("{:08X} {:08X}", be32(&h, 0x10), be32(&h, 0x14)));
    Some(g)
}

fn gb(h: &[u8], len: u64, ext: &str) -> Option<Game> {
    let hd = h.get(0x134..0x150)?;
    let sum = hd[..0x19].iter().fold(0u8, |a, &b| a.wrapping_sub(b).wrapping_sub(1));
    let magic = h[0x104..0x108] == [0xCE, 0xED, 0x66, 0x66];
    if !(magic && (sum == hd[0x19] || matches!(ext, "gb" | "gbc"))) || len < 0x4000 {
        return None;
    }
    let cgb = hd[0x0F] & 0x80 != 0;
    let mut g = Game::new(if cgb { Platform::Gbc } else { Platform::Gb }, if cgb { "GBC" } else { "GB" });
    g.title = text(&hd[..if cgb { 11 } else { 16 }]);
    if cgb && is_code(&hd[11..15]) {
        g.id = text(&hd[11..15]);
        g.region = nintendo_region(hd[14]).into();
    }
    if g.region.is_empty() && hd[0x16] == 0 {
        g.region = "Japan".into();
    }
    g.version = format!("1.{}", hd[0x18]);
    g.add("Compatibility", match hd[0x0F] {
        0xC0 => "Game Boy Color only",
        0x80 => "Game Boy and Game Boy Color",
        _ => "Game Boy",
    });
    g.add("Super Game Boy", yes_no(hd[0x12] == 3));
    g.add("Cartridge", match hd[0x13] {
        0 => "ROM only",
        1..=3 => "MBC1",
        5 | 6 => "MBC2",
        8 | 9 => "ROM + RAM",
        0x0B..=0x0D => "MMM01",
        0x0F | 0x10 => "MBC3 + clock",
        0x11..=0x13 => "MBC3",
        0x19..=0x1B => "MBC5",
        0x1C..=0x1E => "MBC5 + rumble",
        0x22 => "MBC7",
        0xFC => "Pocket Camera",
        0xFE => "HuC3",
        0xFF => "HuC1",
        _ => "Unknown",
    });
    if hd[0x14] <= 8 {
        g.add("ROM size", format!("{} KB", 32u32 << hd[0x14]));
    }
    g.add("Save RAM", match hd[0x15] { 2 => "8 KB", 3 => "32 KB", 4 => "128 KB", 5 => "64 KB", _ => "None" });
    g.add("Header checksum", if sum == hd[0x19] { "Valid" } else { "Invalid" });
    Some(g)
}

fn gba(h: &[u8], len: u64) -> Option<Game> {
    let hd = h.get(0xA0..0xC0)?;
    let sum = hd[..0x1D].iter().fold(0u8, |a, &b| a.wrapping_sub(b)).wrapping_sub(0x19);
    if hd[0x12] != 0x96 || sum != hd[0x1D] || len > 64 << 20 {
        return None;
    }
    let mut g = Game::new(Platform::Gba, "GBA");
    g.title = text(&hd[..12]);
    if is_code(&hd[12..16]) {
        g.id = format!("AGB-{}", text(&hd[12..16]));
        g.region = nintendo_region(hd[15]).into();
    }
    g.version = format!("1.{}", hd[0x1C]);
    g.add("Maker code", text(&hd[16..18]));
    g.add("Header checksum", "Valid");
    Some(g)
}

fn nds(src: &mut dyn Source, h: &[u8]) -> Option<Game> {
    if h.len() < 0x200 || crc16(&h[..0x15E]) != le16(h, 0x15E) {
        return None;
    }
    let mut g = Game::new(Platform::Ds, "NDS");
    g.title = text(&h[..12]);
    let internal = g.title.clone();
    if is_code(&h[12..16]) {
        g.id = format!("NTR-{}", text(&h[12..16]));
        g.region = nintendo_region(h[15]).into();
    }
    g.version = format!("1.{}", h[0x1E]);
    g.add("Hardware", match h[0x12] { 2 => "DS + DSi enhanced", 3 => "DSi only", _ => "Nintendo DS" });
    g.add("Maker code", text(&h[16..18]));
    if h[0x14] < 16 {
        g.add("Cartridge size", format!("{} KB", 128u32 << h[0x14]));
    }
    let banner = le32(h, 0x68) as u64;
    if let Some(b) = (banner != 0).then(|| src.bytes(banner, 0x840)).flatten() {
        g.icon = nds_icon(&b);
        // Titre anglais, sinon japonais : « titre / sous-titre / éditeur »
        let t = [1usize, 0].into_iter().map(|l| utf16(&b[0x240 + l * 0x100..][..0x100], false)).find(|t| !t.is_empty());
        if let Some(t) = t {
            let lines: Vec<&str> = t.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
            if let Some((publisher, title)) = lines.split_last().filter(|(_, t)| !t.is_empty()) {
                g.title = title.join(" ");
                g.add("Publisher", publisher);
            } else {
                g.title = lines.join(" ");
            }
            g.add("Internal title", internal);
        }
    }
    Some(g)
}

fn crc16(data: &[u8]) -> u16 {
    data.iter().fold(0xFFFFu16, |mut crc, &b| {
        crc ^= b as u16;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xA001 } else { crc >> 1 };
        }
        crc
    })
}

/// Icône 32×32, tuiles 8×8 en 4 bits, palette BGR555.
fn nds_icon(b: &[u8]) -> Option<Vec<u8>> {
    let mut px = vec![0u8; 32 * 32 * 4];
    for i in 0..1024usize {
        let v = (b[0x20 + i / 2] >> ((i & 1) * 4)) & 15;
        if v == 0 {
            continue;
        }
        let (tile, inner) = (i / 64, i % 64);
        let (x, y) = ((tile % 4) * 8 + inner % 8, (tile / 4) * 8 + inner / 8);
        let c = le16(b, 0x220 + v as usize * 2);
        let up = |s: u16| (((c >> s) & 31) as u32 * 255 / 31) as u8;
        px[(y * 32 + x) * 4..][..4].copy_from_slice(&[up(0), up(5), up(10), 255]);
    }
    png_upscaled(&px, 32, 32, 8)
}

/// Encode une petite image RGBA en PNG, agrandie sans flou.
fn png_upscaled(px: &[u8], w: usize, h: usize, k: usize) -> Option<Vec<u8>> {
    let mut big = Vec::with_capacity(w * h * k * k * 4);
    for y in 0..h * k {
        for x in 0..w * k {
            big.extend_from_slice(&px[(y / k * w + x / k) * 4..][..4]);
        }
    }
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, (w * k) as u32, (h * k) as u32);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    e.write_header().ok()?.write_image_data(&big).ok()?;
    Some(out)
}

// ─── Nintendo : disques et Switch ────────────────────────────────────────────

fn nintendo_region(c: u8) -> &'static str {
    match c {
        b'E' | b'N' => "USA",
        b'P' | b'X' | b'Y' | b'Z' | b'L' | b'M' => "Europe",
        b'J' => "Japan",
        b'D' => "Germany",
        b'F' => "France",
        b'S' => "Spain",
        b'I' => "Italy",
        b'K' | b'Q' | b'T' => "Korea",
        b'W' => "Taiwan",
        b'C' => "China",
        b'U' => "Australia",
        b'R' => "Russia",
        b'H' => "Netherlands",
        b'A' | b'O' => "World",
        _ => "",
    }
}

fn nintendo_disc(src: &mut dyn Source, off: u64, format: &str) -> Option<Game> {
    let h = src.bytes(off, 0x80)?;
    let platform = if be32(&h, 0x18) == 0x5D1C_9EA3 {
        Platform::Wii
    } else if be32(&h, 0x1C) == 0xC233_9F3D {
        Platform::GameCube
    } else {
        return None;
    };
    let mut g = Game::new(platform, format);
    g.title = text(&h[0x20..0x80]);
    if is_code(&h[..6]) {
        g.id = text(&h[..6]);
        g.region = nintendo_region(h[3]).into();
        g.add("Maker code", text(&h[4..6]));
    }
    g.version = format!("1.{}", h[7]);
    g.add("Disc", h[6] as u32 + 1);
    if platform == Platform::GameCube && off == 0 {
        gc_banner(src, &mut g);
    }
    Some(g)
}

/// Bannière `opening.bnr` d'un disque GameCube : image 96×32 et textes.
fn gc_banner(src: &mut dyn Source, g: &mut Game) -> Option<()> {
    let p = src.bytes(0x424, 8)?;
    let size = be32(&p, 4) as usize;
    if size > 8 << 20 {
        return None;
    }
    let fst = src.bytes(be32(&p, 0) as u64, size)?;
    let count = be32(&fst, 8) as usize;
    let names = count.checked_mul(12)?;
    let at = (1..count.min(size / 12)).find_map(|i| {
        let e = &fst[i * 12..i * 12 + 12];
        let n = names + (be32(e, 0) & 0xFF_FFFF) as usize;
        (e[0] == 0 && fst.get(n..n + 12)?.eq_ignore_ascii_case(b"opening.bnr\0")).then(|| be32(e, 4))
    })?;
    let b = src.bytes(at as u64, 0x1960)?;
    if !b.starts_with(b"BNR") {
        return None;
    }
    let mut px = vec![0u8; 96 * 32 * 4];
    for i in 0..96 * 32usize {
        let (tile, inner) = (i / 16, i % 16);
        let (x, y) = ((tile % 24) * 4 + inner % 4, (tile / 24) * 4 + inner / 4);
        let c = be16(&b, 0x20 + i * 2) as u32;
        let rgba = if c & 0x8000 != 0 {
            [(c >> 10 & 31) * 255 / 31, (c >> 5 & 31) * 255 / 31, (c & 31) * 255 / 31, 255]
        } else {
            [(c >> 8 & 15) * 17, (c >> 4 & 15) * 17, (c & 15) * 17, (c >> 12 & 7) * 255 / 7]
        };
        px[(y * 96 + x) * 4..][..4].copy_from_slice(&rgba.map(|v| v as u8));
    }
    g.icon = png_upscaled(&px, 96, 32, 4);
    g.add("Publisher", text(&b[0x18A0..0x18E0]));
    g.add("Description", text(&b[0x18E0..0x1960]));
    Some(())
}

fn wad(src: &mut dyn Source, h: &[u8]) -> Option<Game> {
    let up = |v: u32| (v as u64 + 63) & !63;
    let tmd_off = 64 + up(be32(h, 8)) + up(be32(h, 0x10));
    let tmd = src.bytes(tmd_off, 0x1E4)?;
    let mut g = Game::new(Platform::Wii, "WAD");
    let code = &tmd[0x190..0x194];
    if is_code(code) {
        g.id = text(code);
        g.region = nintendo_region(code[3]).into();
    }
    g.version = be16(&tmd, 0x1DC).to_string();
    g.kind = match be32(&tmd, 0x18C) {
        0x0001_0001 => "WiiWare / Virtual Console",
        0x0001_0002 => "System Channel",
        0x0001_0005 => "Additional Content (DLC)",
        1 => "System Title",
        _ => "Channel",
    }
    .into();
    g.add("Title ID", format!("{:016X}", be64(&tmd, 0x18C)));
    Some(g)
}

fn wiiu_disc(h: &[u8], format: &str) -> Game {
    // « WUP-P-ARDE-… »
    let mut g = Game::new(Platform::WiiU, format);
    let code: Vec<u8> = h.iter().take(10).copied().collect();
    g.id = text(&code);
    if let Some(&r) = code.get(9) {
        g.region = nintendo_region(r).into();
    }
    g
}

fn wux(src: &mut dyn Source, h: &[u8]) -> Option<Game> {
    let sector = le32(h, 8) as u64;
    let total = le64(h, 0x10);
    if !(0x100..=1 << 24).contains(&sector) {
        return None;
    }
    let data = (0x20 + total.div_ceil(sector).checked_mul(4)?).next_multiple_of(sector);
    let first = data.checked_add(le32(&src.bytes(0x20, 4)?, 0) as u64 * sector)?;
    let head = src.bytes(first, 16).unwrap_or_default();
    let mut g = if head.starts_with(b"WUP-") {
        wiiu_disc(&head, "WUX")
    } else {
        Game::new(Platform::WiiU, "WUX")
    };
    g.add("Uncompressed size", format_file_size(total));
    Some(g)
}

struct Entry {
    name: String,
    off: u64,
    size: u64,
}

/// Table des fichiers d'une archive PFS0 (NSP) ou HFS0 (XCI).
fn switch_entries(src: &mut dyn Source, at: u64) -> Option<Vec<Entry>> {
    let h = src.bytes(at, 16)?;
    let rec = match &h[..4] {
        b"PFS0" => 0x18usize,
        b"HFS0" => 0x40,
        _ => return None,
    };
    let (n, strings) = (le32(&h, 4) as usize, le32(&h, 8) as usize);
    if n > 4096 || strings > 1 << 20 {
        return None;
    }
    let t = src.bytes(at + 16, n * rec + strings)?;
    let base = at + 16 + t.len() as u64;
    (0..n)
        .map(|i| {
            let e = &t[i * rec..];
            let name = text(t.get(n * rec + le32(e, 16) as usize..)?);
            Some(Entry { name, off: base.checked_add(le64(e, 0))?, size: le64(e, 8) })
        })
        .collect()
}

fn nsp(src: &mut dyn Source, name: &str) -> Option<Game> {
    let entries = switch_entries(src, 0)?;
    let mut g = Game::new(Platform::Switch, if ext_of(name) == "nsz" { "NSZ" } else { "NSP" });
    switch_common(src, &entries, name, &mut g);
    Some(g)
}

fn xci(src: &mut dyn Source, base: u64, name: &str) -> Option<Game> {
    let h = src.bytes(base + 0x100, 0x40)?;
    let mut g = Game::new(Platform::Switch, if ext_of(name) == "xcz" { "XCZ" } else { "XCI" });
    let gb = match h[0x0D] { 0xFA => 1, 0xF8 => 2, 0xF0 => 4, 0xE0 => 8, 0xE1 => 16, 0xE2 => 32, _ => 0 };
    let root = base.checked_add(le64(&h, 0x30)).and_then(|o| switch_entries(src, o)).unwrap_or_default();
    let secure = root.iter().find(|e| e.name == "secure").map(|e| e.off);
    let entries = secure.and_then(|o| switch_entries(src, o)).unwrap_or_default();
    switch_common(src, &entries, name, &mut g);
    if gb > 0 {
        g.add("Game card", format!("{gb} GB"));
    }
    Some(g)
}

fn switch_common(src: &mut dyn Source, entries: &[Entry], name: &str, g: &mut Game) {
    let hex16 = |s: &str| s.len() == 16 && s.starts_with("01") && s.bytes().all(|c| c.is_ascii_hexdigit());
    let tags = name_tags(name);
    let mut id = tags.iter().find(|t| hex16(t)).cloned();
    if id.is_none() {
        // L'identifiant de droits (nom du ticket) commence par le Title ID
        id = entries
            .iter()
            .filter(|e| e.name.ends_with(".tik"))
            .find_map(|e| e.name.get(..16).filter(|s| hex16(s)).map(str::to_string));
    }
    let mut version = tags.iter().find_map(|t| t.strip_prefix('v')?.parse::<u32>().ok());
    if let Some(e) = entries.iter().find(|e| e.name.ends_with(".cnmt.xml") && e.size < 1 << 20) {
        if let Some(x) = src.bytes(e.off, e.size as usize) {
            let x = String::from_utf8_lossy(&x).into_owned();
            id = xml(&x, "Id").map(|s| s.trim_start_matches("0x").to_string()).filter(|s| hex16(s)).or(id);
            version = xml(&x, "Version").and_then(|v| v.parse().ok()).or(version);
        }
    }
    if let Some(id) = id {
        let id = id.to_ascii_uppercase();
        g.kind = match &id[13..] {
            "000" => "Game",
            "800" => "Game Update",
            _ => "Additional Content (DLC)",
        }
        .into();
        g.id = id;
    }
    if let Some(v) = version {
        g.version = v.to_string();
        g.add("Release", v >> 16);
    }
    if let Some(e) = entries.iter().filter(|e| e.name.ends_with(".jpg") && e.size < MAX_ICON as u64).max_by_key(|e| e.size) {
        g.icon = src.bytes(e.off, e.size as usize).and_then(|b| jpeg_to_png(&b));
    }
    let nca = entries.iter().filter(|e| e.name.ends_with(".nca") || e.name.ends_with(".ncz")).count();
    g.add("Content files", nca);
    g.add("Ticket", yes_no(entries.iter().any(|e| e.name.ends_with(".tik"))));
}

fn nro(src: &mut dyn Source) -> Game {
    let mut g = Game::new(Platform::Switch, "NRO");
    g.kind = "Homebrew".into();
    let assets = src.bytes(0x18, 4).map(|b| le32(&b, 0) as u64);
    if let Some((at, a)) = assets.and_then(|at| Some((at, src.bytes(at, 0x28)?))) {
        if a.starts_with(b"ASET") {
            let mut part = |o: usize, max: usize| {
                let n = le64(&a, o + 8) as usize;
                (n > 0 && n <= max).then(|| src.bytes(at.checked_add(le64(&a, o))?, n)).flatten()
            };
            g.icon = part(8, MAX_ICON).and_then(|b| jpeg_to_png(&b));
            if let Some(n) = part(0x18, 0x10000).filter(|n| n.len() >= 0x3070) {
                let utf8 = |b: &[u8]| String::from_utf8_lossy(b).split('\0').next().unwrap_or("").trim().to_string();
                g.title = utf8(&n[..0x200]);
                g.version = utf8(&n[0x3060..0x3070]);
                g.add("Author", utf8(&n[0x200..0x300]));
            }
        }
    }
    g
}

fn jpeg_to_png(b: &[u8]) -> Option<Vec<u8>> {
    let mut d = jpeg_decoder::Decoder::new(b);
    d.read_info().ok()?;
    let i = d.info()?;
    if i.width > 2048 || i.height > 2048 || i.pixel_format != jpeg_decoder::PixelFormat::RGB24 {
        return None;
    }
    let rgb = d.decode().ok()?;
    let rgba: Vec<u8> = rgb.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
    png_upscaled(&rgba, i.width as usize, i.height as usize, 1)
}

// ─── Sega Saturn ─────────────────────────────────────────────────────────────

fn saturn(h: &[u8]) -> Option<Game> {
    let off = [0usize, 16].into_iter().find(|&o| h.get(o..o + 15) == Some(b"SEGA SEGASATURN"))?;
    let h = h.get(off..off + 0x100)?;
    let mut g = Game::new(Platform::Saturn, if off == 0 { "ISO" } else { "BIN (raw CD image)" });
    g.title = text(&h[0x60..0xD0]);
    g.id = text(&h[0x20..0x2A]);
    g.version = text(&h[0x2A..0x30]).trim_start_matches('V').to_string();
    g.region = text(&h[0x40..0x4A])
        .chars()
        .filter_map(|c| match c {
            'J' => Some("Japan"),
            'T' => Some("Asia"),
            'U' => Some("USA"),
            'E' => Some("Europe"),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(", ");
    g.add("Maker", text(&h[0x10..0x20]));
    let d = text(&h[0x30..0x38]);
    if d.len() == 8 && d.is_ascii() {
        g.add("Release date", format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..]));
    }
    g.add("Disc", text(&h[0x38..0x40]).trim_start_matches("CD-"));
    Some(g)
}

// ─── Microsoft ───────────────────────────────────────────────────────────────

fn xbox_iso(src: &mut dyn Source) -> Option<Game> {
    let mut fs = Xdvdfs::open(src)?;
    if let Some(b) = fs.file("default.xbe", 0x4000) {
        return xbe(&b, "ISO");
    }
    let b = fs.file("default.xex", 0x10000)?;
    let mut g = xex(&b, "ISO")?;
    // `nxeart` : paquet STFS contenant le titre et l'image du jeu
    if let Some(art) = fs.file("nxeart", 0x9_71A) {
        if let Some(a) = stfs(&mut MemSource(art)) {
            g.title = a.title;
            g.icon = a.icon;
        }
    }
    Some(g)
}

/// Title ID Microsoft : deux lettres d'éditeur + numéro (« MS-074 »).
fn ms_serial(id: u32) -> String {
    let (a, b) = ((id >> 24) as u8, (id >> 16) as u8);
    if a.is_ascii_uppercase() && b.is_ascii_uppercase() {
        format!("{}{}-{:03}", a as char, b as char, id & 0xFFFF)
    } else {
        String::new()
    }
}

fn xbe(b: &[u8], format: &str) -> Option<Game> {
    if !b.starts_with(b"XBEH") {
        return None;
    }
    let cert = le32(b, 0x118).checked_sub(le32(b, 0x104))? as usize;
    let c = b.get(cert..cert.checked_add(0xB0)?)?;
    let mut g = Game::new(Platform::Xbox, format);
    let id = le32(c, 8);
    g.id = format!("{id:08X}");
    g.title = utf16(&c[0x0C..0x5C], false);
    g.version = le32(c, 0xAC).to_string();
    let r = le32(c, 0xA0);
    g.region = join_flags(r, &[(1, "USA"), (2, "Japan"), (4, "Europe / Australia"), (0x8000_0000, "Debug")]);
    g.add("Serial", ms_serial(id));
    g.add("Disc", le32(c, 0xA8).saturating_add(1));
    Some(g)
}

fn join_flags(v: u32, names: &[(u32, &str)]) -> String {
    names.iter().filter(|(m, _)| v & m != 0).map(|(_, n)| *n).collect::<Vec<_>>().join(", ")
}

fn xex_version(v: u32) -> String {
    format!("{}.{}.{}.{}", v >> 28, v >> 24 & 15, v >> 8 & 0xFFFF, v & 0xFF)
}

fn xex(b: &[u8], format: &str) -> Option<Game> {
    if !b.starts_with(b"XEX2") {
        return None;
    }
    let mut g = Game::new(Platform::Xbox360, format);
    let count = be32(b, 0x14).min(256) as usize;
    let exec = (0..count).find(|i| be32(b, 0x18 + i * 8) == 0x0004_0006).map(|i| be32(b, 0x1C + i * 8) as usize);
    if let Some(e) = exec.and_then(|o| b.get(o..o.checked_add(24)?)) {
        let id = be32(e, 12);
        g.id = format!("{id:08X}");
        g.version = xex_version(be32(e, 4));
        g.add("Serial", ms_serial(id));
        g.add("Media ID", format!("{:08X}", be32(e, 0)));
        if e[19] > 0 {
            g.add("Disc", format!("{} / {}", e[18], e[19]));
        }
    }
    let region = be32(b, (be32(b, 0x10) as usize).saturating_add(0x178));
    g.region = if region == u32::MAX {
        "Region free".into()
    } else {
        join_flags(region, &[(0xFF, "USA"), (0xFF00, "Japan / Asia"), (0xFF_0000, "Europe / Australia")])
    };
    Some(g)
}

fn stfs(src: &mut dyn Source) -> Option<Game> {
    let h = src.bytes(0, 0x971A)?;
    let mut g = Game::new(Platform::Xbox360, text(&h[..4]));
    let display = utf16(&h[0x411..0x511], true);
    let title = utf16(&h[0x1691..0x1711], true);
    g.title = if title.is_empty() { display.clone() } else { title };
    let id = be32(&h, 0x360);
    g.id = format!("{id:08X}");
    g.version = xex_version(be32(&h, 0x358));
    g.kind = match be32(&h, 0x344) {
        0x1 => "Saved Game",
        0x2 => "Additional Content (DLC)",
        0x1000 => "Xbox 360 Title",
        0x4000 => "Installed Game",
        0x5000 => "Original Xbox Game",
        0x7000 => "Game on Demand",
        0x9000 => "Avatar Item",
        0x1_0000 => "Profile",
        0x2_0000 => "Gamer Picture",
        0x3_0000 => "Theme",
        0x8_0000 => "Game Demo",
        0xB_0000 => "Title Update",
        0xD_0000 => "Xbox Live Arcade",
        _ => "Package",
    }
    .into();
    if display != g.title {
        g.add("Content name", display);
    }
    g.add("Serial", ms_serial(id));
    g.add("Publisher", utf16(&h[0x1611..0x1691], true));
    g.add("Media ID", format!("{:08X}", be32(&h, 0x354)));
    let pic = |len: usize, at: usize| {
        let n = be32(&h, len) as usize;
        (n <= 0x4000).then(|| h[at..at + n].to_vec()).filter(|p| p.starts_with(b"\x89PNG"))
    };
    g.icon = pic(0x1716, 0x571A).or_else(|| pic(0x1712, 0x171A));
    Some(g)
}

fn xvd(h: &[u8]) -> Game {
    // Conteneur commun à la Xbox One et aux Series X|S : rien dans la partie
    // lisible ne permet de distinguer les deux générations.
    let mut g = Game::new(Platform::XboxSeries, "XVC");
    g.kind = "Package".into();
    g.add("Drive size", format_file_size(le64(h, 0x218)));
    let secs = (le64(h, 0x210) / 10_000_000).saturating_sub(11_644_473_600);
    if (1..4_102_444_800).contains(&secs) {
        let (y, m, d) = civil(secs / 86400);
        g.add("Created", format!("{y}-{m:02}-{d:02}"));
    }
    g
}

/// Jours depuis 1970 → date civile.
fn civil(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as u64, m, doy - (153 * mp + 2) / 5 + 1)
}

// ─── Archives et dossiers ────────────────────────────────────────────────────

type Zip = zip::ZipArchive<File>;

fn zip_read(z: &mut Zip, name: &str, max: u64) -> Option<Vec<u8>> {
    let f = z.by_name(name).ok()?;
    if f.size() > max {
        return None;
    }
    let mut v = Vec::new();
    f.take(max).read_to_end(&mut v).ok()?;
    Some(v)
}

/// Paquet MSIX Xbox, ou archive contenant un jeu.
fn parse_zip(path: &Path) -> Result<(Game, String), PKGError> {
    let mut z = File::open(path)
        .ok()
        .and_then(|f| Zip::new(f).ok())
        .ok_or_else(|| PKGError("Unable to read this ZIP archive.".into()))?;
    if let Some(m) = zip_read(&mut z, "AppxManifest.xml", 4 << 20) {
        let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let m = String::from_utf8_lossy(&m).into_owned();
        return msix(&mut z, &m)
            .map(|g| (g, name))
            .ok_or_else(|| PKGError("This is a Windows app package, not an Xbox game.".into()));
    }
    // Plus gros fichier d'abord : la ROM plutôt que les notices
    let mut files: Vec<(u64, String)> = (0..z.len())
        .filter_map(|i| {
            let f = z.by_index_raw(i).ok()?;
            (f.is_file() && EXTENSIONS.contains(&ext_of(f.name()).as_str())).then(|| (f.size(), f.name().to_string()))
        })
        .collect();
    files.sort_by(|a, b| b.cmp(a));
    if files.first().is_some_and(|f| f.0 > MAX_ROM) {
        return Err(PKGError("The game in this ZIP is too large to read directly. Extract it first.".into()));
    }
    for (_, n) in files.into_iter().take(4) {
        let short = n.rsplit(['/', '\\']).next().unwrap_or(&n).to_string();
        let Some(data) = zip_read(&mut z, &n, MAX_ROM) else { continue };
        if let Some(mut g) = identify(&mut MemSource(data), &short) {
            g.format = format!("{} in ZIP", g.format);
            return Ok((g, short));
        }
    }
    Err(PKGError("No supported game found in this ZIP archive.".into()))
}

/// Contenu de la première balise `tag` (avec ou sans attributs).
fn xml(x: &str, tag: &str) -> Option<String> {
    let mut rest = x;
    let open = format!("<{tag}");
    loop {
        let after = &rest[rest.find(&open)? + open.len()..];
        if after.starts_with(['>', ' ', '\t', '\r', '\n']) {
            let body = &after[after.find('>')? + 1..];
            let v = body[..body.find('<')?].trim();
            let v = v.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&");
            return Some(v.split_whitespace().collect::<Vec<_>>().join(" "));
        }
        rest = after;
    }
}

fn attr(x: &str, tag: &str, name: &str) -> Option<String> {
    let t = &x[x.find(&format!("<{tag} "))?..];
    let t = &t[..t.find('>')?];
    let v = &t[t.find(&format!(" {name}=\""))? + name.len() + 3..];
    Some(v[..v.find('"')?].to_string())
}

fn msix(z: &mut Zip, m: &str) -> Option<Game> {
    let xbox = m.contains("Windows.Xbox") || z.index_for_name("MicrosoftGame.config").is_some();
    if !xbox {
        return None;
    }
    let mut g = Game::new(Platform::XboxSeries, "MSIX");
    g.kind = "Package".into();
    g.title = xml(m, "DisplayName").filter(|t| !t.starts_with("ms-resource")).unwrap_or_default();
    g.id = attr(m, "Identity", "Name").unwrap_or_default();
    g.version = attr(m, "Identity", "Version").unwrap_or_default();
    g.add("Publisher", xml(m, "PublisherDisplayName").unwrap_or_default());
    g.add("Architecture", attr(m, "Identity", "ProcessorArchitecture").unwrap_or_default());
    if let Some(l) = xml(m, "Logo") {
        g.icon = zip_read(z, &l.replace('\\', "/"), MAX_ICON as u64).filter(|b| b.starts_with(b"\x89PNG"));
    }
    Some(g)
}

fn cue_target(path: &Path) -> Option<std::path::PathBuf> {
    if std::fs::metadata(path).ok()?.len() > 1 << 20 {
        return None;
    }
    let raw = std::fs::read(path).ok()?;
    let cue = String::from_utf8_lossy(&raw);
    let line = cue.lines().map(str::trim).find(|l| l.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("FILE ")))?;
    let rest = line[5..].trim();
    let name = match rest.strip_prefix('"') {
        Some(q) => q.split('"').next()?,
        None => rest.rsplit_once(' ').map(|(n, _)| n).unwrap_or(rest),
    };
    // Seul le nom compte : le fichier doit être à côté de la feuille CUE
    let name = name.rsplit(['/', '\\']).next()?;
    let bin = path.with_file_name(name);
    bin.is_file().then_some(bin)
}

fn parse_dir(dir: &Path) -> Option<Game> {
    let small = |p: std::path::PathBuf, max: usize| {
        (std::fs::metadata(&p).ok()?.len() <= max as u64).then(|| std::fs::read(&p).ok()).flatten()
    };
    for sub in [dir.join("PS3_GAME"), dir.to_path_buf()] {
        if let Some(sfo) = small(sub.join("PARAM.SFO"), 1 << 20) {
            if sub.join("USRDIR").is_dir() {
                return sfo_game(Platform::Ps3, "Folder", &sfo, small(sub.join("ICON0.PNG"), MAX_ICON));
            }
        }
    }
    let meta = small(dir.join("meta").join("meta.xml"), 1 << 20)?;
    let m = String::from_utf8_lossy(&meta).into_owned();
    let mut g = Game::new(Platform::WiiU, "Folder");
    g.title = ["longname_en", "longname_ja", "longname_fr"]
        .into_iter()
        .find_map(|t| xml(&m, t).filter(|s| !s.is_empty()))?;
    g.id = xml(&m, "product_code").unwrap_or_default();
    g.version = xml(&m, "title_version").unwrap_or_default();
    let region = xml(&m, "region").and_then(|r| u32::from_str_radix(&r, 16).ok()).unwrap_or(0);
    g.region = join_flags(region, &[(1, "Japan"), (2, "USA"), (4, "Europe")]);
    g.add("Title ID", xml(&m, "title_id").unwrap_or_default());
    g.add("Publisher", xml(&m, "publisher_en").unwrap_or_default());
    g.icon = small(dir.join("meta").join("iconTex.tga"), 4 << 20).and_then(|b| tga_to_png(&b));
    Some(g)
}

/// TGA 32 bits non compressé (icônes Wii U).
fn tga_to_png(b: &[u8]) -> Option<Vec<u8>> {
    let (w, h) = (le16(b, 12) as usize, le16(b, 14) as usize);
    if b.len() < 18 || b[2] != 2 || b[16] != 32 || w == 0 || h == 0 || w > 1024 || h > 1024 {
        return None;
    }
    let px = b.get(18 + b[0] as usize..)?.get(..w * h * 4)?;
    let top_down = b[17] & 0x20 != 0;
    let mut out = Vec::with_capacity(px.len());
    for y in 0..h {
        let row = if top_down { y } else { h - 1 - y };
        out.extend(px[row * w * 4..][..w * 4].chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]));
    }
    png_upscaled(&out, w, h, 1)
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_file() => e.metadata().map(|m| m.len()).unwrap_or(0),
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            _ => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    //! Chaque test fabrique un en-tête minimal conforme au format visé.
    //! `FLOWPKG_FIXTURES=dossier cargo test` conserve ces fichiers.
    use super::*;

    fn put(b: &mut [u8], o: usize, v: &[u8]) {
        b[o..o + v.len()].copy_from_slice(v);
    }

    fn check(name: &str, data: Vec<u8>) -> PKGInfo {
        let keep = std::env::var_os("FLOWPKG_FIXTURES").map(std::path::PathBuf::from);
        let dir = keep.unwrap_or_else(|| std::env::temp_dir().join(format!("flowpkg-{}", std::process::id())));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, data).unwrap();
        load(&p).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    fn assert_game(i: &PKGInfo, platform: Platform, title: &str, id: &str, region: &str) {
        assert_eq!((&*i.platform, &*i.title, &*i.content_id, &*i.region), (platform.code(), title, id, region));
    }

    fn detail<'a>(i: &'a PKGInfo, k: &str) -> &'a str {
        i.details.iter().find(|(n, _)| &**n == k).map(|(_, v)| &**v).unwrap_or("")
    }

    fn sfo(pairs: &[(&str, &str)]) -> Vec<u8> {
        let (mut idx, mut keys, mut data) = (vec![], vec![], vec![]);
        for (k, v) in pairs {
            let n = v.len() as u32 + 1;
            idx.extend((keys.len() as u16).to_le_bytes());
            idx.extend(0x0204u16.to_le_bytes());
            idx.extend(n.to_le_bytes());
            idx.extend(n.to_le_bytes());
            idx.extend((data.len() as u32).to_le_bytes());
            keys.extend(k.bytes().chain([0]));
            data.extend(v.bytes().chain([0]));
        }
        let ko = 20 + idx.len() as u32;
        let mut out = b"\0PSF\x01\x01\0\0".to_vec();
        for v in [ko, ko + keys.len() as u32, pairs.len() as u32] {
            out.extend(v.to_le_bytes());
        }
        [out, idx, keys, data].concat()
    }

    fn art(w: usize, h: usize) -> Vec<u8> {
        let px: Vec<u8> = (0..w * h).flat_map(|i| [(i % w * 255 / w) as u8, 90, (i / w * 255 / h) as u8, 255]).collect();
        png_upscaled(&px, w, h, 1).unwrap()
    }

    /// ISO 9660 : `dir` vide = fichiers à la racine.
    fn iso_image(dir: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
        let rec = |name: &[u8], lba: u32, size: u32, flags: u8| {
            let mut r = vec![0u8; (33 + name.len() + 1) & !1];
            r[0] = r.len() as u8;
            put(&mut r, 2, &lba.to_le_bytes());
            put(&mut r, 10, &size.to_le_bytes());
            r[25] = flags;
            r[32] = name.len() as u8;
            put(&mut r, 33, name);
            r
        };
        let mut b = vec![0u8; 22 * 2048];
        put(&mut b, 16 * 2048, b"\x01CD001\x01\0PLAYSTATION");
        put(&mut b, 16 * 2048 + 40, b"MYDISC");
        put(&mut b, 16 * 2048 + 813, b"19990215");
        put(&mut b, 16 * 2048 + 156, &rec(&[0], 20, 2048, 2));
        let mut list = [rec(&[0], 20, 2048, 2), rec(&[1], 20, 2048, 2)].concat();
        for (n, d) in files {
            let lba = (b.len() / 2048) as u32;
            list.extend(rec(format!("{n};1").as_bytes(), lba, d.len() as u32, 0));
            b.extend_from_slice(d);
            b.resize(b.len().next_multiple_of(2048), 0);
        }
        if dir.is_empty() {
            put(&mut b, 20 * 2048, &list);
        } else {
            put(&mut b, 20 * 2048, &rec(dir.as_bytes(), 21, 2048, 2));
            put(&mut b, 21 * 2048, &list);
        }
        b.resize(b.len().max(400 * 2048), 0);
        b
    }

    /// Secteurs bruts de 2352 octets, mode 2.
    fn raw(iso: &[u8]) -> Vec<u8> {
        iso.chunks(2048)
            .flat_map(|s| {
                let mut r = vec![0u8; 2352];
                put(&mut r, 0, &[0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0]);
                r[15] = 2;
                put(&mut r, 24, s);
                r
            })
            .collect()
    }

    #[test]
    fn playstation_discs() {
        let ps1 = raw(&iso_image("", &[("SYSTEM.CNF", b"BOOT = cdrom:\\SLES_012.34;1\r\nTCB = 4\r\n")]));
        let i = check("Star Racer (Europe).bin", ps1);
        assert_game(&i, Platform::Ps1, "Star Racer", "SLES-01234", "Europe");
        assert_eq!(detail(&i, "Mastered"), "1999-02-15");
        let i = check("Star Racer (Europe).cue", b"FILE \"Star Racer (Europe).bin\" BINARY\r\n  TRACK 01 MODE2/2352\r\n".to_vec());
        assert_game(&i, Platform::Ps1, "Star Racer", "SLES-01234", "Europe");

        let ps2 = iso_image("", &[("SYSTEM.CNF", b"BOOT2 = cdrom0:\\SLUS_200.62;1\r\nVER = 1.02\r\nVMODE = NTSC\r\n")]);
        let i = check("Neon City.iso", ps2.clone());
        assert_game(&i, Platform::Ps2, "Neon City", "SLUS-20062", "USA");
        assert_eq!((&*i.app_version, detail(&i, "Video mode")), ("1.02", "NTSC"));

        // CSO : un bloc sur deux compressé
        let n = ps2.len() / 2048;
        let (mut index, mut body) = (vec![], vec![]);
        let base = 24 + (n as u32 + 1) * 4;
        for (k, s) in ps2.chunks(2048).enumerate() {
            let at = base + body.len() as u32;
            if k % 2 == 0 {
                let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
                std::io::Write::write_all(&mut e, s).unwrap();
                index.extend(at.to_le_bytes());
                body.extend(e.finish().unwrap());
            } else {
                index.extend((at | 0x8000_0000).to_le_bytes());
                body.extend_from_slice(s);
            }
        }
        index.extend((base + body.len() as u32).to_le_bytes());
        let mut cso = b"CISO\x18\0\0\0".to_vec();
        cso.extend((ps2.len() as u64).to_le_bytes());
        cso.extend(2048u32.to_le_bytes());
        cso.extend([1, 0, 0, 0]);
        let i = check("Neon City.cso", [cso, index, body].concat());
        assert_game(&i, Platform::Ps2, "Neon City", "SLUS-20062", "USA");
        assert_eq!(&*i.format, "CSO");
    }

    #[test]
    fn playstation_sfo() {
        let icon = art(320, 176);
        let s3 = sfo(&[("APP_VER", "01.03"), ("CATEGORY", "DG"), ("PS3_SYSTEM_VER", "04.2100"), ("TITLE", "Deep Orbit"), ("TITLE_ID", "BLES01234")]);
        let i = check("disc.iso", iso_image("PS3_GAME", &[("PARAM.SFO", &s3), ("ICON0.PNG", &icon)]));
        assert_game(&i, Platform::Ps3, "Deep Orbit", "BLES01234", "Europe");
        assert_eq!((detail(&i, "Required firmware"), &*i.category_name), ("4.2100", "Disc Game"));
        assert_eq!(i.icon_data.as_deref(), Some(&icon[..]));

        for (cat, platform) in [("MG", Platform::Psp), ("ME", Platform::Ps1)] {
            let s = sfo(&[("CATEGORY", cat), ("DISC_ID", "ULUS10041"), ("TITLE", "Pocket Quest")]);
            let mut b = b"\0PBP\0\0\x01\0".to_vec();
            let (a, e) = (40 + s.len() as u32, 40 + (s.len() + icon.len()) as u32);
            for o in [40, a, e, e, e, e, e, e] {
                b.extend(o.to_le_bytes());
            }
            let i = check(&format!("EBOOT-{cat}.PBP"), [b, s, icon.clone()].concat());
            assert_game(&i, platform, "Pocket Quest", "ULUS10041", "USA");
            assert!(i.icon_data.is_some());
        }

        let mut p = vec![0u8; 0x400];
        put(&mut p, 0, b"\x7FPKG\x80\0\0\x01");
        put(&mut p, 0x30, b"EP0001-NPEB00123_00-SOMEGAME00000001");
        let i = check("Some Game.pkg", p);
        assert_game(&i, Platform::Ps3, "Some Game", "NPEB00123", "Europe");
        assert_eq!(detail(&i, "Signature"), "Retail");
    }

    #[test]
    fn nintendo_cartridges() {
        let mut b = vec![0u8; 16 + 0x8000 + 0x2000];
        put(&mut b, 0, b"NES\x1A\x02\x01\x43\x00");
        let i = check("Pixel Hero (USA).nes", b);
        assert_game(&i, Platform::Nes, "Pixel Hero", "", "USA");
        assert_eq!((detail(&i, "Mapper"), detail(&i, "PRG ROM"), detail(&i, "Battery save")), ("4", "32 KB", "Yes"));

        for copier in [0usize, 512] {
            let mut b = vec![0u8; copier + 0x20000];
            let h = copier + 0xFFC0;
            put(&mut b, h, b"MAGIC FOREST         \x31\x02\x07\x03\x02\x33\x00");
            put(&mut b, h + 0x1C, &[0xCB, 0xED, 0x34, 0x12]);
            let i = check(&format!("Magic_Forest{copier}.sfc"), b);
            assert_game(&i, Platform::Snes, &format!("Magic Forest{copier}"), "", "Europe");
            assert_eq!((detail(&i, "Mapping"), detail(&i, "Save RAM"), detail(&i, "Checksum")), ("HiROM / FastROM", "8 KB", "0x1234"));
        }

        for (cgb, name, platform) in [(0u8, "Block Fall.gb", Platform::Gb), (0xC0, "Block Fall.gbc", Platform::Gbc)] {
            let mut b = vec![0u8; 0x8000];
            put(&mut b, 0x104, &[0xCE, 0xED, 0x66, 0x66]);
            put(&mut b, 0x134, b"BLOCKFALL");
            if cgb != 0 {
                put(&mut b, 0x13F, b"BFLE");
            }
            b[0x143] = cgb;
            put(&mut b, 0x147, &[0x1B, 5, 3, 1]);
            b[0x14D] = b[0x134..0x14D].iter().fold(0u8, |a, x| a.wrapping_sub(*x).wrapping_sub(1));
            let i = check(name, b);
            assert_eq!((&*i.platform, &*i.title), (platform.code(), "Block Fall"));
            assert_eq!((detail(&i, "Cartridge"), detail(&i, "ROM size"), detail(&i, "Header checksum")), ("MBC5", "1024 KB", "Valid"));
        }

        let mut b = vec![0u8; 0x8000];
        put(&mut b, 0xA0, b"SKYFLYER\0\0\0\0ASFP01\x96");
        b[0xBD] = b[0xA0..0xBD].iter().fold(0u8, |a, x| a.wrapping_sub(*x)).wrapping_sub(0x19);
        let i = check("Sky Flyer.gba", b);
        assert_game(&i, Platform::Gba, "Sky Flyer", "AGB-ASFP", "Europe");

        let mut z = vec![0u8; 0x1000];
        put(&mut z, 0, &[0x80, 0x37, 0x12, 0x40]);
        put(&mut z, 0x20, b"HOVER KART          ");
        put(&mut z, 0x3B, b"NHKE\x01");
        let v: Vec<u8> = z.chunks(2).flat_map(|c| [c[1], c[0]]).collect();
        let n: Vec<u8> = z.chunks(4).flat_map(|c| [c[3], c[2], c[1], c[0]]).collect();
        for (name, d) in [("Hover Kart.z64", z), ("Hover Kart.v64", v), ("Hover Kart.n64", n)] {
            let i = check(name, d);
            assert_game(&i, Platform::N64, "Hover Kart", "NUS-NHKE", "USA");
            assert_eq!(&*i.app_version, "1.1");
        }
    }

    #[test]
    fn nintendo_ds() {
        let mut b = vec![0u8; 0x2000];
        put(&mut b, 0, b"PUPPYPARK\0\0\0APPF01");
        put(&mut b, 0x68, &0x1000u32.to_le_bytes());
        let crc = crc16(&b[..0x15E]);
        put(&mut b, 0x15E, &crc.to_le_bytes());
        for k in 0..512 {
            b[0x1020 + k] = ((k / 32 % 15 + 1) * 17) as u8;
        }
        for c in 1..16u16 {
            put(&mut b, 0x1220 + c as usize * 2, &(c * 2 | (31 - c) << 5 | 20 << 10).to_le_bytes());
        }
        let t: Vec<u8> = "Puppy Park\nSunny Days\nStudio Demo".encode_utf16().flat_map(u16::to_le_bytes).collect();
        put(&mut b, 0x1340, &t);
        let i = check("puppy.nds", b);
        assert_game(&i, Platform::Ds, "Puppy Park Sunny Days", "NTR-APPF", "France");
        assert_eq!(detail(&i, "Publisher"), "Studio Demo");
        let icon = crate::render::decode_png_icon(i.icon_data.as_ref().unwrap()).unwrap();
        assert_eq!((icon.width, icon.pixels[0] >> 24), (256, 255));
    }

    fn disc_header(wii: bool) -> Vec<u8> {
        let mut h = vec![0u8; 0x80];
        put(&mut h, 0, if wii { b"RABP01\0\x01" } else { b"GABE01\0\0" });
        if wii {
            put(&mut h, 0x18, &0x5D1C_9EA3u32.to_be_bytes());
        } else {
            put(&mut h, 0x1C, &0xC233_9F3Du32.to_be_bytes());
        }
        put(&mut h, 0x20, b"Island Party");
        h
    }

    #[test]
    fn nintendo_discs() {
        let h = disc_header(true);
        let mut iso = vec![0u8; 0x10000];
        put(&mut iso, 0, &h);
        let mut wbfs = vec![0u8; 0x1000];
        put(&mut wbfs, 0, b"WBFS\0\0\0\0\x09\x15");
        put(&mut wbfs, 0x200, &h);
        let mut rvz = vec![0u8; 0x1000];
        put(&mut rvz, 0, b"RVZ\x01");
        put(&mut rvz, 0x24, &4_699_979_776u64.to_be_bytes());
        put(&mut rvz, 0x58, &h);
        for (name, d) in [("a.iso", iso), ("a.wbfs", wbfs), ("a.rvz", rvz)] {
            assert_game(&check(name, d), Platform::Wii, "Island Party", "RABP01", "Europe");
        }

        let mut gc = vec![0u8; 0x8000];
        put(&mut gc, 0, &disc_header(false));
        put(&mut gc, 0x424, &0x1000u32.to_be_bytes());
        put(&mut gc, 0x428, &36u32.to_be_bytes());
        put(&mut gc, 0x1000, &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2]);
        put(&mut gc, 0x100C, &[0, 0, 0, 0, 0, 0, 0x20, 0, 0, 0, 0x19, 0x60]);
        put(&mut gc, 0x1018, b"opening.bnr\0");
        put(&mut gc, 0x2000, b"BNR1");
        put(&mut gc, 0x2020, &[0xFC; 0x1800]);
        put(&mut gc, 0x38A0, b"Studio Demo");
        let i = check("b.gcm", gc);
        assert_game(&i, Platform::GameCube, "Island Party", "GABE01", "USA");
        assert_eq!(detail(&i, "Publisher"), "Studio Demo");
        assert!(i.icon_data.is_some());

        let mut wux = vec![0u8; 0x18000];
        put(&mut wux, 0, &[b'W', b'U', b'X', b'0', 0x2E, 0xD0, 0x99, 0x10, 0, 0x80, 0, 0]);
        put(&mut wux, 0x10, &0x10000u64.to_le_bytes());
        put(&mut wux, 0x8000, b"WUP-P-ARDP-00-1");
        assert_game(&check("Garden World.wux", wux), Platform::WiiU, "Garden World", "WUP-P-ARDP", "Europe");
        let mut wud = vec![0u8; 0x8000];
        put(&mut wud, 0, b"WUP-P-ARDE-00-1");
        assert_game(&check("Garden World.wud", wud), Platform::WiiU, "Garden World", "WUP-P-ARDE", "USA");
    }

    #[test]
    fn wii_u_folder() {
        let dir = std::env::temp_dir().join(format!("flowpkg-wiiu-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("meta")).unwrap();
        std::fs::write(dir.join("meta/meta.xml"), "<menu><title_id type=\"hexBinary\">0005000010101D00</title_id><region type=\"hexBinary\">00000004</region><product_code type=\"string\">WUP-P-ARPP</product_code><longname_en type=\"string\">Garden\nWorld &amp; Co</longname_en></menu>").unwrap();
        let mut tga = vec![0u8; 18 + 4 * 4 * 4];
        put(&mut tga, 0, &[0, 0, 2]);
        put(&mut tga, 12, &[4, 0, 4, 0, 32, 8]);
        std::fs::write(dir.join("meta/iconTex.tga"), tga).unwrap();
        let i = load(&dir).unwrap();
        assert_game(&i, Platform::WiiU, "Garden World & Co", "WUP-P-ARPP", "Europe");
        assert!(i.icon_data.is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn switch_archive(magic: &[u8], rec: usize, files: &[(&str, &[u8])]) -> Vec<u8> {
        let (mut table, mut names, mut data) = (vec![], vec![], vec![]);
        for (n, d) in files {
            let mut e = vec![0u8; rec];
            put(&mut e, 0, &(data.len() as u64).to_le_bytes());
            put(&mut e, 8, &(d.len() as u64).to_le_bytes());
            put(&mut e, 16, &(names.len() as u32).to_le_bytes());
            table.extend(e);
            names.extend(n.bytes().chain([0]));
            data.extend_from_slice(d);
        }
        let mut h = magic.to_vec();
        h.extend((files.len() as u32).to_le_bytes());
        h.extend((names.len() as u32).to_le_bytes());
        h.extend([0; 4]);
        [h, table, names, data].concat()
    }

    #[test]
    fn nintendo_switch() {
        let tik = "0100abcd1234e0000000000000000005.tik";
        let i = check("Cloud Runner [v65536].nsp", switch_archive(b"PFS0", 0x18, &[("aa.nca", &[0; 64]), (tik, &[0; 16])]));
        assert_game(&i, Platform::Switch, "Cloud Runner", "0100ABCD1234E000", "");
        assert_eq!((&*i.app_version, detail(&i, "Release"), &*i.category_name), ("65536", "1", "Game"));

        let secure = switch_archive(b"HFS0", 0x40, &[("aa.nca", &[0; 64]), ("bb.nca", &[0; 64])]);
        let mut x = vec![0u8; 0xF000];
        put(&mut x, 0x100, b"HEAD");
        x[0x10D] = 0xE0;
        put(&mut x, 0x130, &0xF000u64.to_le_bytes());
        x.extend(switch_archive(b"HFS0", 0x40, &[("update", &[]), ("secure", &secure)]));
        let i = check("Cloud Runner [0100ABCD1234E800].xci", x);
        assert_game(&i, Platform::Switch, "Cloud Runner", "0100ABCD1234E800", "");
        assert_eq!((detail(&i, "Game card"), detail(&i, "Content files"), &*i.category_name), ("8 GB", "2", "Game Update"));
    }

    #[test]
    fn sega_saturn() {
        let mut b = vec![b' '; 0x100];
        put(&mut b, 0, b"SEGA SEGASATURN SEGA ENTERPRISES");
        put(&mut b, 0x20, b"MK-81000  V1.00519960301CD-1/2  JUE");
        put(&mut b, 0x60, b"RALLY STORM");
        b.resize(0x8000, 0);
        let full = raw(&b);
        let mut mode1 = full.clone();
        mode1.copy_within(24..24 + 0x100, 16); // le mode 1 commence à l'octet 16
        for (name, d) in [("s.iso", b), ("s.bin", mode1)] {
            let i = check(name, d);
            assert_game(&i, Platform::Saturn, "RALLY STORM", "MK-81000", "Japan, USA, Europe");
            assert_eq!((&*i.app_version, detail(&i, "Release date"), detail(&i, "Disc")), ("1.005", "1996-03-01", "1/2"));
        }
    }

    fn xdvdfs(name: &str, file: &[u8]) -> Vec<u8> {
        let mut b = vec![0u8; 0x11000];
        put(&mut b, 0x10000, b"MICROSOFT*XBOX*MEDIA");
        put(&mut b, 0x10014, &33u32.to_le_bytes());
        put(&mut b, 0x10018, &2048u32.to_le_bytes());
        // Racine « m.bin », puis le fichier voulu dans la branche gauche
        put(&mut b, 0x10800, &[8, 0, 0, 0]);
        b[0x1080D] = 5;
        put(&mut b, 0x1080E, b"m.bin");
        put(&mut b, 0x10824, &34u32.to_le_bytes());
        put(&mut b, 0x10828, &(file.len() as u32).to_le_bytes());
        b[0x1082D] = name.len() as u8;
        put(&mut b, 0x1082E, name.as_bytes());
        b.extend_from_slice(file);
        b
    }

    #[test]
    fn xbox_generations() {
        let mut x = vec![0u8; 0x1000];
        put(&mut x, 0, b"XBEH");
        put(&mut x, 0x104, &0x10000u32.to_le_bytes());
        put(&mut x, 0x118, &0x10178u32.to_le_bytes());
        put(&mut x, 0x178 + 8, &0x4D53_004Au32.to_le_bytes());
        let t: Vec<u8> = "Ring Battle".encode_utf16().flat_map(u16::to_le_bytes).collect();
        put(&mut x, 0x178 + 12, &t);
        x[0x178 + 0xA0] = 5;
        let i = check("game.iso", xdvdfs("default.xbe", &x));
        assert_game(&i, Platform::Xbox, "Ring Battle", "4D53004A", "USA, Europe / Australia");
        assert_eq!(detail(&i, "Serial"), "MS-074");
        assert_game(&check("default.xbe", x), Platform::Xbox, "Ring Battle", "4D53004A", "USA, Europe / Australia");

        let mut e = vec![0u8; 0x2000];
        put(&mut e, 0, b"XEX2");
        put(&mut e, 0x10, &0x200u32.to_be_bytes());
        put(&mut e, 0x14, &1u32.to_be_bytes());
        put(&mut e, 0x18, &0x0004_0006u32.to_be_bytes());
        put(&mut e, 0x1C, &0x100u32.to_be_bytes());
        put(&mut e, 0x104, &0x2000_0300u32.to_be_bytes());
        put(&mut e, 0x10C, &0x4D53_07E6u32.to_be_bytes());
        put(&mut e, 0x112, &[1, 2]);
        put(&mut e, 0x378, &u32::MAX.to_be_bytes());
        let i = check("Ring Battle 3.iso", xdvdfs("default.xex", &e));
        assert_game(&i, Platform::Xbox360, "Ring Battle 3", "4D5307E6", "Region free");
        assert_eq!((&*i.app_version, detail(&i, "Disc")), ("2.0.3.0", "1 / 2"));

        let mut s = vec![0u8; 0xB000];
        put(&mut s, 0, b"LIVE");
        put(&mut s, 0x344, &0xD_0000u32.to_be_bytes());
        put(&mut s, 0x360, &0x5841_0801u32.to_be_bytes());
        let t: Vec<u8> = "Geometry Blast".encode_utf16().flat_map(u16::to_be_bytes).collect();
        put(&mut s, 0x411, &t);
        let icon = art(64, 64);
        put(&mut s, 0x1712, &(icon.len() as u32).to_be_bytes());
        put(&mut s, 0x171A, &icon);
        let i = check("5841080100000001", s);
        assert_game(&i, Platform::Xbox360, "Geometry Blast", "58410801", "");
        assert_eq!((&*i.category_name, detail(&i, "Serial")), ("Xbox Live Arcade", "XA-2049"));
        assert!(i.icon_data.is_some());

        let mut v = vec![0u8; 0x1000];
        put(&mut v, 0x200, b"msft-xvd");
        put(&mut v, 0x210, &((1_604_966_400u64 + 11_644_473_600) * 10_000_000).to_le_bytes());
        put(&mut v, 0x218, &(50u64 << 30).to_le_bytes());
        let i = check("Speed Horizon.xvc", v);
        assert_game(&i, Platform::XboxSeries, "Speed Horizon", "", "");
        assert_eq!(detail(&i, "Created"), "2020-11-10");
    }

    #[test]
    fn archives() {
        use std::io::Write;
        let zip = |files: &[(&str, &[u8])]| {
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            for (n, d) in files {
                w.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
                w.write_all(d).unwrap();
            }
            w.finish().unwrap().into_inner()
        };
        let mut nes = vec![0u8; 0x4010];
        put(&mut nes, 0, b"NES\x1A\x01");
        let i = check("pack.zip", zip(&[("readme.txt", b"hello"), ("roms/Pixel Hero (Japan).nes", &nes)]));
        assert_game(&i, Platform::Nes, "Pixel Hero", "", "Japan");

        let m = b"<Package><Identity Name=\"Demo.Game\" Version=\"1.2.0.0\"/><Properties><DisplayName>Demo Game</DisplayName><Logo>img\\l.png</Logo></Properties><TargetDeviceFamily Name=\"Windows.Xbox\"/></Package>";
        let i = check("demo.msix", zip(&[("AppxManifest.xml", m), ("img/l.png", &art(50, 50))]));
        assert_game(&i, Platform::XboxSeries, "Demo Game", "Demo.Game", "");
        assert!(i.icon_data.is_some() && &*i.app_version == "1.2.0.0");
    }

    /// Ni panique ni fausse détection sur des données quelconques ou tronquées.
    #[test]
    fn garbage_is_rejected() {
        let mut seed = 1u32;
        let mut noise = |n: usize| -> Vec<u8> {
            (0..n).map(|_| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (seed >> 24) as u8 }).collect()
        };
        for n in [0usize, 1, 15, 16, 200, 0x8000, 0x20000] {
            assert!(identify(&mut MemSource(noise(n)), "x.dat").is_none());
            assert!(identify(&mut MemSource(vec![0; n]), "x.dat").is_none());
        }
        let magics: [(usize, &[u8]); 20] = [
            (0, b"\x7FPKG"), (0, b"\0PBP"), (0, b"NES\x1A"), (0, b"FDS\x1A"), (0, b"XBEH"), (0, b"XEX2"), (0, b"LIVE"),
            (0x200, b"msft-xvd"), (0, b"PFS0"), (0x100, b"HEAD"), (0x10, b"NRO0"), (0, b"WUP-"), (0, b"WUX0"),
            (0, b"RVZ\x01"), (0, b"WBFS"), (0, b"CISO"), (0, b"\0\0\0\x20Is"), (0, b"SEGA SEGASATURN"),
            (0x10000, b"MICROSOFT*XBOX*MEDIA"), (0x8001, b"CD001"),
        ];
        for (at, m) in magics {
            for n in [16usize, 64, 0x210, 0x400, 0x9800, 0x20000] {
                for fill in 0..3 {
                    let mut b = match fill { 0 => vec![0; n], 1 => vec![0xFF; n], _ => noise(n) };
                    if at + m.len() <= n {
                        put(&mut b, at, m);
                        let _ = identify(&mut MemSource(b.clone()), "x.iso");
                        let _ = CsoSource::new(Box::new(MemSource(b))).map(|mut c| identify(&mut c, "x").is_some());
                    }
                }
            }
        }
    }

    #[test]
    fn platforms_have_unique_codes() {
        for p in Platform::ALL {
            assert_eq!(Platform::from_code(p.code()), Some(*p));
        }
    }
}
