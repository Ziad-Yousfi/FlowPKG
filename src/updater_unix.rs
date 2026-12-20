//! Vérification des mises à jour et installation automatique sous Linux et macOS.
//!
//! Utilise l'API GitHub Releases (HTTPS via ureq) et télécharge l'archive
//! adaptée au système : `.tar.gz` sous Linux, `.zip` sous macOS, ou `.flatpak`
//! quand l'application tourne dans un bac à sable Flatpak.

use std::io::Read;
use std::path::Path;
use std::process::Command;

const REPO: &str = "Ziad-Yousfi/FlowPKG";
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct UpdateInfo {
    pub version: String,
    pub download_url: String,
    pub asset_name: String,
}

fn parse_version(v: &str) -> (u32, u32, u32) {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let mut parts = [0u32; 3];
    for (i, p) in v.split('.').take(3).enumerate() {
        let digits: String = p.chars().take_while(|c| c.is_ascii_digit()).collect();
        parts[i] = digits.parse().unwrap_or(0);
    }
    (parts[0], parts[1], parts[2])
}

fn json_string_field(json: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\"");
    let start = json.find(&pat)?;
    let rest = &json[start + pat.len()..];
    let colon = rest.find(':')?;
    let rest = rest[colon + 1..].trim_start();
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn find_asset_url(json: &str, filename: &str) -> Option<String> {
    let pat = "\"browser_download_url\"";
    let wanted = filename.to_ascii_lowercase();
    let mut off = 0;
    while let Some(pos) = json[off..].find(pat) {
        let abs = off + pos;
        let rest = &json[abs + pat.len()..];
        if let Some(colon) = rest.find(':') {
            let after = rest[colon + 1..].trim_start();
            if let Some(after) = after.strip_prefix('"') {
                if let Some(end) = after.find('"') {
                    let url = &after[..end];
                    if url.to_ascii_lowercase().ends_with(&wanted) {
                        return Some(url.to_string());
                    }
                }
            }
        }
        off = abs + pat.len();
    }
    None
}

pub fn is_flatpak() -> bool {
    std::env::var_os("FLATPAK_ID").is_some() || Path::new("/.flatpak-info").exists()
}

fn asset_for_system() -> &'static str {
    if is_flatpak() {
        "FlowPKG-x86_64.flatpak"
    } else if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "FlowPKG-macOS-arm64.zip"
        } else {
            "FlowPKG-macOS-x86_64.zip"
        }
    } else {
        "FlowPKG-linux-x86_64.tar.gz"
    }
}

/// Vérifie la dernière release GitHub. Retourne `Ok(None)` si l'application est à jour.
pub fn check_latest() -> Result<Option<UpdateInfo>, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let resp = ureq::get(&url)
        .set("User-Agent", "FlowPKG-Updater")
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| e.to_string())?;
    if resp.status() != 200 {
        return Err(format!("HTTP {}", resp.status()));
    }
    let json = resp.into_string().map_err(|e| e.to_string())?;
    let Some(tag) = json_string_field(&json, "tag_name") else {
        return Ok(None);
    };
    if parse_version(&tag) <= parse_version(CURRENT_VERSION) {
        return Ok(None);
    }
    let asset_name = asset_for_system();
    let Some(download_url) = find_asset_url(&json, asset_name) else {
        return Ok(None);
    };
    Ok(Some(UpdateInfo {
        version: tag,
        download_url,
        asset_name: asset_name.to_string(),
    }))
}

/// Télécharge l'archive de mise à jour dans le dossier temporaire.
pub fn download_and_install(info: &UpdateInfo) -> Result<String, String> {
    let resp = ureq::get(&info.download_url)
        .set("User-Agent", "FlowPKG-Updater")
        .call()
        .map_err(|e| format!("téléchargement impossible : {e}"))?;
    if resp.status() != 200 {
        return Err(format!("HTTP {}", resp.status()));
    }
    let mut data = Vec::new();
    resp.into_reader()
        .read_to_end(&mut data)
        .map_err(|e| format!("lecture impossible : {e}"))?;
    if data.is_empty() {
        return Err("fichier téléchargé vide".into());
    }
    let dest = std::env::temp_dir().join(&info.asset_name);
    std::fs::write(&dest, &data).map_err(|e| format!("écriture impossible : {e}"))?;

    let name = info.asset_name.to_ascii_lowercase();
    if name.ends_with(".flatpak") {
        install_flatpak(&dest)
    } else if name.ends_with(".tar.gz") {
        install_tar_gz(&dest)
    } else if name.ends_with(".zip") {
        install_zip(&dest)
    } else {
        Err(format!("archive non reconnue : {}", info.asset_name))
    }
}

fn install_flatpak(bundle: &Path) -> Result<String, String> {
    let out = Command::new("flatpak")
        .args(["install", "--user", "-y", "--noninteractive", "--bundle"])
        .arg(bundle)
        .output();
    match out {
        Ok(o) if o.status.success() => {
            Ok("Mise à jour Flatpak installée. Redémarrez FlowPKG.".into())
        }
        _ => Ok(format!(
            "Le fichier de mise à jour Flatpak a été téléchargé ici :\n{}\n\nInstallez-le avec :\nflatpak install --user --bundle \"{}\"",
            bundle.display(),
            bundle.display()
        )),
    }
}

fn install_tar_gz(archive_path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(archive_path).map_err(|e| format!("lecture impossible : {e}"))?;
    let decoder = flate2::read::GzDecoder::new(&bytes[..]);
    let mut archive = tar::Archive::new(decoder);
    let entries = archive
        .entries()
        .map_err(|e| format!("archive tar.gz invalide : {e}"))?;
    let mut new_binary: Option<Vec<u8>> = None;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("archive tar.gz invalide : {e}"))?;
        let path = entry
            .path()
            .map_err(|e| format!("archive tar.gz invalide : {e}"))?
            .into_owned();
        let is_flowpkg = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n == "flowpkg")
            .unwrap_or(false);
        if is_flowpkg && entry.header().entry_type().is_file() {
            let mut buf = Vec::new();
            entry
                .read_to_end(&mut buf)
                .map_err(|e| format!("lecture de l'archive impossible : {e}"))?;
            new_binary = Some(buf);
            break;
        }
    }
    let data = new_binary.ok_or_else(|| "binaire flowpkg absent de l'archive".to_string())?;
    replace_current_exe(&data)?;
    Ok("Mise à jour installée. Redémarrez FlowPKG.".into())
}

fn install_zip(archive_path: &Path) -> Result<String, String> {
    let file = std::fs::File::open(archive_path).map_err(|e| format!("ouverture impossible : {e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("archive zip invalide : {e}"))?;
    let mut new_binary: Option<Vec<u8>> = None;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| format!("archive zip invalide : {e}"))?;
        if entry.name().ends_with("Contents/MacOS/FlowPKG") {
            let mut buf = Vec::new();
            entry
                .read_to_end(&mut buf)
                .map_err(|e| format!("lecture de l'archive impossible : {e}"))?;
            new_binary = Some(buf);
            break;
        }
    }
    let data = new_binary.ok_or_else(|| "exécutable FlowPKG absent de l'archive zip".to_string())?;
    replace_current_exe(&data)?;
    Ok("Mise à jour installée. Redémarrez FlowPKG.".into())
}

/// Remplace l'exécutable courant par `bytes` (écriture temporaire puis renommage).
fn replace_current_exe(bytes: &[u8]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("chemin de l'exécutable inconnu : {e}"))?;
    let exe = exe.canonicalize().unwrap_or(exe);
    let file_name = exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("flowpkg");
    let tmp = exe.with_file_name(format!(".{file_name}.update"));
    std::fs::write(&tmp, bytes).map_err(|e| {
        format!(
            "écriture impossible dans {} : {e}",
            exe.parent().map(|p| p.display().to_string()).unwrap_or_default()
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755));
    }
    if let Err(e) = std::fs::rename(&tmp, &exe) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!(
            "remplacement de {} impossible : {e}. Installez la mise à jour manuellement.",
            exe.display()
        ));
    }
    Ok(())
}
