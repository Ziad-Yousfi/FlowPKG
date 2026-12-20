//! Vérification des mises à jour via l'API GitHub Releases (WinHTTP).
//!
//! Au démarrage, l'application compare sa version (`CARGO_PKG_VERSION`) à la
//! dernière release publiée sur GitHub. Si une version plus récente existe, on
//! demande à l'utilisateur s'il veut l'installer, puis on télécharge le
//! programme d'installation et on le lance en mode silencieux.

use std::ffi::c_void;
use std::path::PathBuf;

use windows_sys::Win32::Foundation::BOOL;
use windows_sys::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
    INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

const REPO: &str = "Ziad-Yousfi/FlowPKG";
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const INSTALLER_NAME: &str = "FlowPKG_Setup.exe";

pub struct UpdateInfo {
    pub version: String,
    pub download_url: String,
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

/// Requête HTTPS GET simple. Retourne le corps de la réponse si le code est 200.
unsafe fn http_get(host: &str, path: &str) -> Result<Vec<u8>, String> {
    let agent = to_wide("FlowPKG-Updater");
    let host_w = to_wide(host);
    let verb = to_wide("GET");
    let path_w = to_wide(path);
    let headers = to_wide("User-Agent: FlowPKG\r\nAccept: application/vnd.github+json\r\n");

    let session = Handle(WinHttpOpen(
        agent.as_ptr(),
        WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
        std::ptr::null(),
        std::ptr::null(),
        0,
    ));
    if session.0.is_null() {
        return Err("WinHTTP: ouverture de session impossible".into());
    }

    let connect = Handle(WinHttpConnect(
        session.0,
        host_w.as_ptr(),
        INTERNET_DEFAULT_HTTPS_PORT,
        0,
    ));
    if connect.0.is_null() {
        return Err("WinHTTP: connexion impossible".into());
    }

    let request = Handle(WinHttpOpenRequest(
        connect.0,
        verb.as_ptr(),
        path_w.as_ptr(),
        std::ptr::null(),
        std::ptr::null(),
        std::ptr::null(),
        WINHTTP_FLAG_SECURE,
    ));
    if request.0.is_null() {
        return Err("WinHTTP: requête impossible".into());
    }

    // Suivre automatiquement les redirections (GitHub renvoie vers un autre hôte).
    let redirect: u32 = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
    WinHttpSetOption(
        request.0,
        WINHTTP_OPTION_REDIRECT_POLICY,
        &redirect as *const u32 as *const c_void,
        std::mem::size_of::<u32>() as u32,
    );

    let headers_len = headers.len().saturating_sub(1) * 2;
    if WinHttpSendRequest(
        request.0,
        headers.as_ptr(),
        headers_len as u32,
        std::ptr::null(),
        0,
        0,
        0,
    ) == 0
    {
        return Err("WinHTTP: envoi de la requête impossible".into());
    }

    if WinHttpReceiveResponse(request.0, std::ptr::null_mut()) == 0 {
        return Err("WinHTTP: réponse non reçue".into());
    }

    let mut status: u32 = 0;
    let mut status_len: u32 = std::mem::size_of::<u32>() as u32;
    let ok = WinHttpQueryHeaders(
        request.0,
        WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
        std::ptr::null(),
        &mut status as *mut u32 as *mut c_void,
        &mut status_len,
        std::ptr::null_mut(),
    );
    if ok == 0 || status != 200 {
        return Err(format!("HTTP {status}"));
    }

    let mut body: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let mut read: u32 = 0;
        let res: BOOL = WinHttpReadData(
            request.0,
            chunk.as_mut_ptr() as *mut c_void,
            chunk.len() as u32,
            &mut read,
        );
        if res == 0 {
            return Err("WinHTTP: lecture impossible".into());
        }
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read as usize]);
        if body.len() > 64 * 1024 * 1024 {
            return Err("Réponse trop volumineuse".into());
        }
    }
    Ok(body)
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

fn check_latest_release() -> Result<Option<UpdateInfo>, String> {
    let path = format!("/repos/{REPO}/releases/latest");
    let body = unsafe { http_get("api.github.com", &path)? };
    let json = String::from_utf8_lossy(&body);
    let Some(tag) = json_string_field(&json, "tag_name") else {
        return Ok(None);
    };
    if parse_version(&tag) <= parse_version(CURRENT_VERSION) {
        return Ok(None);
    }
    let Some(download_url) = find_asset_url(&json, INSTALLER_NAME) else {
        return Ok(None);
    };
    Ok(Some(UpdateInfo {
        version: tag,
        download_url,
    }))
}

/// Vérifie les mises à jour dans un fil de fond, puis appelle `done`.
pub fn spawn_check<F: FnOnce(Option<UpdateInfo>) + Send + 'static>(done: F) {
    std::thread::spawn(move || {
        let result = check_latest_release().ok().flatten();
        done(result);
    });
}

/// Télécharge le programme d'installation dans le dossier temporaire.
pub fn download_installer(info: &UpdateInfo) -> Result<PathBuf, String> {
    let url = &info.download_url;
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| "URL de téléchargement invalide".to_string())?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let bytes = unsafe { http_get(host, path)? };
    if bytes.is_empty() {
        return Err("Fichier téléchargé vide".into());
    }
    let version = info.version.trim_start_matches(['v', 'V']);
    let dest = std::env::temp_dir().join(format!("FlowPKG_Setup_{version}.exe"));
    std::fs::write(&dest, &bytes).map_err(|e| format!("Écriture du fichier impossible : {e}"))?;
    Ok(dest)
}
