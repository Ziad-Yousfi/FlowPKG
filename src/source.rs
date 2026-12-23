//! Accès aléatoire aux images de jeu : fichier, mémoire, CSO, CHD et
//! systèmes de fichiers de disque (ISO 9660, XDVDFS).

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};

pub trait Source {
    fn len(&self) -> u64;
    /// Lit au plus `buf.len()` octets ; retourne le nombre d'octets lus.
    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> usize;

    /// Lit exactement `len` octets, sinon `None`.
    fn bytes(&mut self, off: u64, len: usize) -> Option<Vec<u8>> {
        if off.checked_add(len as u64)? > self.len() {
            return None;
        }
        let mut v = vec![0u8; len];
        (self.read_at(off, &mut v) == len).then_some(v)
    }
}

pub struct FileSource {
    file: File,
    len: u64,
}

impl FileSource {
    pub fn new(mut file: File) -> std::io::Result<Self> {
        let len = file.seek(SeekFrom::End(0))?;
        Ok(Self { file, len })
    }
}

impl Source for FileSource {
    fn len(&self) -> u64 {
        self.len
    }
    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> usize {
        if self.file.seek(SeekFrom::Start(off)).is_err() {
            return 0;
        }
        let mut n = 0;
        while n < buf.len() {
            match self.file.read(&mut buf[n..]) {
                Ok(0) | Err(_) => break,
                Ok(k) => n += k,
            }
        }
        n
    }
}

pub struct MemSource(pub Vec<u8>);

impl Source for MemSource {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }
    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> usize {
        let start = off.min(self.0.len() as u64) as usize;
        let n = buf.len().min(self.0.len() - start);
        buf[..n].copy_from_slice(&self.0[start..start + n]);
        n
    }
}

/// Lecture par blocs, avec conservation du dernier bloc décompressé.
fn read_blocks(
    total: u64,
    block: usize,
    off: u64,
    buf: &mut [u8],
    mut load: impl FnMut(u64) -> Option<()>,
    copy: impl Fn(usize, &mut [u8]),
) -> usize {
    let mut n = 0;
    while n < buf.len() && off + (n as u64) < total {
        let pos = off + n as u64;
        if load(pos / block as u64).is_none() {
            break;
        }
        let inner = (pos % block as u64) as usize;
        let k = (block - inner).min(buf.len() - n).min((total - pos) as usize);
        copy(inner, &mut buf[n..n + k]);
        n += k;
    }
    n
}

/// Image ISO compressée CSO (« CISO », blocs deflate).
pub struct CsoSource {
    inner: Box<dyn Source>,
    total: u64,
    block: usize,
    align: u32,
    cur: std::cell::RefCell<(u64, Vec<u8>)>,
}

impl CsoSource {
    pub fn new(mut inner: Box<dyn Source>) -> Result<Self, Box<dyn Source>> {
        let Some(h) = inner.bytes(0, 24) else { return Err(inner) };
        let total = le64(&h, 8);
        let block = le32(&h, 16) as usize;
        let ok = &h[0..4] == b"CISO"
            && (512..=1 << 20).contains(&block)
            && total > 0
            && total < 1 << 40
            && h[21] < 32;
        if !ok {
            return Err(inner);
        }
        Ok(Self { inner, total, block, align: h[21] as u32, cur: std::cell::RefCell::new((u64::MAX, Vec::new())) })
    }

    fn load(inner: &mut dyn Source, block: usize, align: u32, i: u64) -> Option<Vec<u8>> {
        let idx = inner.bytes(24 + i * 4, 8)?;
        let (a, b) = (le32(&idx, 0), le32(&idx, 4));
        let start = ((a & 0x7FFF_FFFF) as u64) << align;
        let end = ((b & 0x7FFF_FFFF) as u64) << align;
        let size = usize::try_from(end.checked_sub(start)?).ok()?;
        if size > block * 2 + (1 << align) {
            return None;
        }
        let end = (start + size as u64).min(inner.len());
        let raw = inner.bytes(start, end.checked_sub(start)? as usize)?;
        let mut out = if a & 0x8000_0000 != 0 {
            raw
        } else {
            let mut out = Vec::with_capacity(block);
            let _ = flate2::read::DeflateDecoder::new(&raw[..])
                .take(block as u64)
                .read_to_end(&mut out);
            out
        };
        out.resize(block, 0);
        Some(out)
    }
}

impl Source for CsoSource {
    fn len(&self) -> u64 {
        self.total
    }
    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> usize {
        let Self { inner, total, block, align, cur } = self;
        read_blocks(
            *total,
            *block,
            off,
            buf,
            |i| {
                if cur.borrow().0 != i {
                    let data = Self::load(inner.as_mut(), *block, *align, i)?;
                    *cur.borrow_mut() = (i, data);
                }
                Some(())
            },
            |at, out| out.copy_from_slice(&cur.borrow().1[at..at + out.len()]),
        )
    }
}

/// Image CHD (MAME) : CD (secteurs de 2448 octets) ou DVD.
pub struct ChdSource {
    chd: chd::Chd<BufReader<File>>,
    total: u64,
    hunk: usize,
    cur: std::cell::RefCell<(u64, Vec<u8>)>,
}

impl ChdSource {
    pub fn new(file: File) -> Option<Self> {
        let chd = chd::Chd::open(BufReader::new(file), None).ok()?;
        let hunk = chd.header().hunk_size() as usize;
        let total = chd.header().logical_bytes();
        if hunk == 0 || hunk > 16 << 20 {
            return None;
        }
        Some(Self { chd, total, hunk, cur: std::cell::RefCell::new((u64::MAX, Vec::new())) })
    }
}

impl Source for ChdSource {
    fn len(&self) -> u64 {
        self.total
    }
    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> usize {
        let Self { chd, total, hunk, cur } = self;
        read_blocks(
            *total,
            *hunk,
            off,
            buf,
            |i| {
                if cur.borrow().0 != i {
                    let mut out = chd.get_hunksized_buffer();
                    let mut tmp = Vec::new();
                    chd.hunk(u32::try_from(i).ok()?).ok()?.read_hunk_in(&mut tmp, &mut out).ok()?;
                    *cur.borrow_mut() = (i, out);
                }
                Some(())
            },
            |at, out| out.copy_from_slice(&cur.borrow().1[at..at + out.len()]),
        )
    }
}

// ─── ISO 9660 ────────────────────────────────────────────────────────────────

/// Disposition des secteurs d'une image CD/DVD.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub stride: u64,
    pub offset: u64,
}

const LAYOUTS: [Layout; 8] = [
    Layout { stride: 2048, offset: 0 },
    Layout { stride: 2352, offset: 16 },
    Layout { stride: 2352, offset: 24 },
    Layout { stride: 2448, offset: 0 },
    Layout { stride: 2448, offset: 16 },
    Layout { stride: 2448, offset: 24 },
    Layout { stride: 2336, offset: 0 },
    Layout { stride: 2336, offset: 8 },
];

/// Cherche le descripteur ISO 9660 dans les dispositions connues.
pub fn detect_iso(src: &mut dyn Source) -> Option<Layout> {
    LAYOUTS.into_iter().find(|l| {
        src.bytes(16 * l.stride + l.offset, 6).is_some_and(|b| &b[1..6] == b"CD001")
    })
}

pub struct Iso<'a> {
    src: &'a mut dyn Source,
    lay: Layout,
}

impl<'a> Iso<'a> {
    pub fn new(src: &'a mut dyn Source, lay: Layout) -> Self {
        Self { src, lay }
    }

    pub fn sectors(&mut self, lba: u64, len: usize) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(len);
        let mut s = lba;
        while out.len() < len {
            let k = (len - out.len()).min(2048);
            out.extend(self.src.bytes(s.checked_mul(self.lay.stride)? + self.lay.offset, k)?);
            s += 1;
        }
        Some(out)
    }

    /// Lit un fichier (chemin séparé par `/`, sans tenir compte de la casse).
    pub fn file(&mut self, path: &str, max: usize) -> Option<Vec<u8>> {
        let pvd = self.sectors(16, 2048)?;
        let mut lba = le32(&pvd, 158) as u64;
        let mut size = le32(&pvd, 166) as usize;
        let parts: Vec<&str> = path.split('/').collect();
        for (i, part) in parts.iter().enumerate() {
            let last = i + 1 == parts.len();
            let dir = self.sectors(lba, size.min(1 << 20))?;
            let (l, s, is_dir) = find_record(&dir, part)?;
            if is_dir == last {
                return None;
            }
            lba = l;
            size = s;
        }
        (size <= max).then(|| self.sectors(lba, size)).flatten()
    }
}

fn find_record(dir: &[u8], name: &str) -> Option<(u64, usize, bool)> {
    let mut p = 0;
    while p < dir.len() {
        let rl = dir[p] as usize;
        if rl == 0 {
            p = (p / 2048 + 1) * 2048; // les entrées ne traversent pas les secteurs
            continue;
        }
        let rec = dir.get(p..p + rl)?;
        if rl >= 34 {
            let nl = rec[32] as usize;
            if let Some(raw) = rec.get(33..33 + nl) {
                let n = String::from_utf8_lossy(raw);
                let n = n.split(';').next().unwrap_or("").trim_end_matches('.');
                if n.eq_ignore_ascii_case(name) {
                    return Some((le32(rec, 2) as u64, le32(rec, 10) as usize, rec[25] & 2 != 0));
                }
            }
        }
        p += rl;
    }
    None
}

// ─── XDVDFS (Xbox / Xbox 360) ────────────────────────────────────────────────

pub struct Xdvdfs<'a> {
    src: &'a mut dyn Source,
    base: u64,
    root: Vec<u8>,
}

impl<'a> Xdvdfs<'a> {
    pub fn open(src: &'a mut dyn Source) -> Option<Self> {
        // Image « XISO », puis partitions de jeu des images complètes (XGD1/2/3)
        for base in [0u64, 0x1830_0000, 0x0FD9_0000, 0x0208_0000] {
            let Some(vd) = src.bytes(base + 0x10000, 32) else { continue };
            if &vd[..20] != b"MICROSOFT*XBOX*MEDIA" {
                continue;
            }
            let size = le32(&vd, 24) as usize;
            if size > 4 << 20 {
                return None;
            }
            let root = src.bytes(base + le32(&vd, 20) as u64 * 2048, size)?;
            return Some(Self { src, base, root });
        }
        None
    }

    /// Lit au plus `max` octets d'un fichier de la racine.
    pub fn file(&mut self, name: &str, max: usize) -> Option<Vec<u8>> {
        let mut stack = vec![0usize];
        let mut visited = 0;
        while let Some(at) = stack.pop() {
            visited += 1;
            if visited > 4096 {
                break;
            }
            let Some(e) = self.root.get(at..at + 14) else { continue };
            let (left, right) = (le16(e, 0) as usize, le16(e, 2) as usize);
            if left == 0xFFFF {
                continue;
            }
            let nl = e[13] as usize;
            if let Some(n) = self.root.get(at + 14..at + 14 + nl) {
                if n.eq_ignore_ascii_case(name.as_bytes()) {
                    let off = self.base + le32(e, 4) as u64 * 2048;
                    let len = (le32(e, 8) as usize).min(max);
                    return self.src.bytes(off, len);
                }
            }
            for child in [left, right] {
                if child != 0 {
                    stack.push(child * 4);
                }
            }
        }
        None
    }
}

// ─── Entiers ─────────────────────────────────────────────────────────────────
// Lecture tolérante : 0 si l'offset dépasse la fin des données.

fn arr<const N: usize>(b: &[u8], o: usize) -> [u8; N] {
    b.get(o..).and_then(|s| s.get(..N)).and_then(|s| s.try_into().ok()).unwrap_or([0; N])
}
pub fn le16(b: &[u8], o: usize) -> u16 { u16::from_le_bytes(arr(b, o)) }
pub fn be16(b: &[u8], o: usize) -> u16 { u16::from_be_bytes(arr(b, o)) }
pub fn le32(b: &[u8], o: usize) -> u32 { u32::from_le_bytes(arr(b, o)) }
pub fn be32(b: &[u8], o: usize) -> u32 { u32::from_be_bytes(arr(b, o)) }
pub fn le64(b: &[u8], o: usize) -> u64 { u64::from_le_bytes(arr(b, o)) }
pub fn be64(b: &[u8], o: usize) -> u64 { u64::from_be_bytes(arr(b, o)) }
