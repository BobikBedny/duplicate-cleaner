use eframe::egui;
use std::{
    collections::HashMap,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};
use walkdir::{DirEntry, WalkDir};


pub const PLAIN_TEXT_EXTS: &[&str] = &[
    "txt", "md", "markdown", "csv", "tsv", "log", "json", "xml", "html", "htm", "yaml", "yml",
    "ini", "cfg", "conf", "toml", "rtf", "tex", "srt",
];

pub const SKIP_DIRS: &[&str] = &[
    "$recycle.bin",
    "system volume information",
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
    "appdata",
    "node_modules",
    ".git",
    ".svn",
    ".hg",
    ".idea",
    ".vscode",
    "__pycache__",
];

const MAX_FILE_SIZE: u64 = 64 * 1024 * 1024;


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchType {
    Full,
    Contents,
    Name,
}

impl MatchType {
    pub fn label(self) -> &'static str {
        match self {
            MatchType::Full => "Полное",
            MatchType::Contents => "Содержимое",
            MatchType::Name => "Имя",
        }
    }

    pub fn color(self) -> egui::Color32 {
        match self {
            MatchType::Full => egui::Color32::from_rgb(220, 80, 80),
            MatchType::Contents => egui::Color32::from_rgb(220, 160, 60),
            MatchType::Name => egui::Color32::from_rgb(100, 150, 220),
        }
    }
}

#[derive(Clone, Debug)]
pub struct FileInfo {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub hash: [u8; 32],
}

#[derive(Clone, Debug)]
pub struct DuplicateEntry {
    pub file: FileInfo,
    pub match_type: MatchType,
    pub group: usize,
}

impl DuplicateEntry {
    pub fn new(file: &FileInfo, match_type: MatchType, group: usize) -> Self {
        Self { file: file.clone(), match_type, group }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocKind {
    PlainText,
    Docx,
    Odt,
}

impl DocKind {
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_lowercase();
        match ext.as_str() {
            "docx" => Some(DocKind::Docx),
            "odt" => Some(DocKind::Odt),
            e if PLAIN_TEXT_EXTS.contains(&e) => Some(DocKind::PlainText),
            _ => None,
        }
    }
}

pub fn extract_text(path: &Path) -> Option<String> {
    match DocKind::from_path(path)? {
        DocKind::PlainText => decode_text(&fs::read(path).ok()?),
        DocKind::Docx => {
            let xml = read_zip_entry(path, "word/document.xml")?;
            Some(xml_to_text(&xml, true))
        }
        DocKind::Odt => {
            let xml = read_zip_entry(path, "content.xml")?;
            Some(xml_to_text(&xml, false))
        }
    }
}

fn read_zip_entry(path: &Path, entry: &str) -> Option<String> {
    let mut archive = zip::ZipArchive::new(File::open(path).ok()?).ok()?;
    let mut file = archive.by_name(entry).ok()?;
    let mut xml = String::new();
    (&mut file).take(MAX_FILE_SIZE).read_to_string(&mut xml).ok()?;
    Some(xml)
}

pub fn decode_text(bytes: &[u8]) -> Option<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return Some(String::from_utf8_lossy(rest).into_owned());
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return Some(encoding_rs::UTF_16LE.decode_without_bom_handling(rest).0.into_owned());
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return Some(encoding_rs::UTF_16BE.decode_without_bom_handling(rest).0.into_owned());
    }
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return None;
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => Some(s.to_owned()),
        Err(_) => Some(encoding_rs::WINDOWS_1251.decode_without_bom_handling(bytes).0.into_owned()),
    }
}

fn xml_to_text(xml: &str, docx: bool) -> String {
    let mut out = String::new();
    let mut rest = xml;
    let mut in_wt = false;

    while !rest.is_empty() {
        if let Some(after_lt) = rest.strip_prefix('<') {
            let Some(gt) = after_lt.find('>') else { break };
            let tag = &after_lt[..gt];
            rest = &after_lt[gt + 1..];

            let closing = tag.starts_with('/');
            let self_closing = tag.ends_with('/');
            let name = tag
                .trim_start_matches('/')
                .split(|c: char| c.is_whitespace() || c == '/')
                .next()
                .unwrap_or("");

            in_wt = docx && !closing && !self_closing && name == "w:t";

            match (closing, name) {
                (false, "w:tab" | "text:tab") => out.push('\t'),
                (false, "w:br" | "w:cr" | "text:line-break") => out.push('\n'),
                (false, "text:s") => out.push(' '),
                (true, "w:p" | "text:p" | "text:h") => out.push('\n'),
                _ => {}
            }
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            let text = &rest[..end];
            rest = &rest[end..];
            if !docx || in_wt {
                out.push_str(&decode_entities(text));
            }
        }
    }
    out
}

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let decoded = rest.find(';').filter(|&j| j <= 10).and_then(|j| {
            let ent = &rest[1..j];
            let ch = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => ent
                    .strip_prefix("#x")
                    .or_else(|| ent.strip_prefix("#X"))
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse::<u32>().ok()))
                    .and_then(char::from_u32),
            };
            ch.map(|c| (c, j))
        });
        match decoded {
            Some((c, j)) => {
                out.push(c);
                rest = &rest[j + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn is_ignorable(c: char) -> bool {
    c.is_whitespace()
        || matches!(c, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{00AD}')
}

pub fn normalize(text: &str) -> String {
    text.chars().filter(|&c| !is_ignorable(c)).collect()
}

pub fn text_hash(text: &str) -> Option<[u8; 32]> {
    let norm = normalize(text);
    if norm.is_empty() {
        return None;
    }
    Some(*blake3::hash(norm.as_bytes()).as_bytes())
}

pub fn content_hash(path: &Path) -> Option<[u8; 32]> {
    text_hash(&extract_text(path)?)
}

pub fn preview_text(path: &Path, max_chars: usize) -> Option<(String, bool)> {
    let text = extract_text(path)?;
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    let truncated = chars.next().is_some();
    Some((head, truncated))
}

fn should_skip_entry(e: &DirEntry) -> bool {
    let name = e.file_name().to_string_lossy();
    if e.file_type().is_dir() {
        SKIP_DIRS.contains(&name.to_lowercase().as_str()) || is_hidden_or_system(e)
    } else {
        name.starts_with("~$") || is_system_file(e)
    }
}

#[cfg(windows)]
fn attributes(e: &DirEntry) -> u32 {
    use walkdir::os::windows::MetadataExt;
    e.metadata().map(|m| m.file_attributes()).unwrap_or(0)
}

#[cfg(windows)]
fn is_hidden_or_system(e: &DirEntry) -> bool {
    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    attributes(e) & (HIDDEN | SYSTEM) != 0
}

#[cfg(windows)]
fn is_system_file(e: &DirEntry) -> bool {
    const SYSTEM: u32 = 0x4;
    attributes(e) & SYSTEM != 0
}

#[cfg(not(windows))]
fn is_hidden_or_system(e: &DirEntry) -> bool {
    e.file_name().to_string_lossy().starts_with('.')
}

#[cfg(not(windows))]
fn is_system_file(_e: &DirEntry) -> bool {
    false
}

pub fn scan_dir(folder: &Path) -> Vec<FileInfo> {
    let mut seen = std::collections::HashSet::<PathBuf>::new();
    WalkDir::new(folder)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !should_skip_entry(e))
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| {
            let size = e.metadata().ok()?.len();
            if size == 0 || size > MAX_FILE_SIZE {
                return None;
            }
            let path = e.into_path();
            DocKind::from_path(&path)?;
            let real = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if !seen.insert(real) {
                return None;
            }
            let name = path.file_name()?.to_string_lossy().into_owned();
            let hash = content_hash(&path)?;
            Some(FileInfo { path, name, size, hash })
        })
        .collect()
}

fn find(parent: &mut [usize], mut x: usize) -> usize {
    while parent[x] != x {
        parent[x] = parent[parent[x]];
        x = parent[x];
    }
    x
}

pub fn compare(files: &[FileInfo]) -> Vec<DuplicateEntry> {
    let mut by_name = HashMap::<&str, Vec<usize>>::new();
    let mut by_content = HashMap::<[u8; 32], Vec<usize>>::new();

    for (i, f) in files.iter().enumerate() {
        by_name.entry(f.name.as_str()).or_default().push(i);
        by_content.entry(f.hash).or_default().push(i);
    }

    let mut parent: Vec<usize> = (0..files.len()).collect();
    for ids in by_name.values().chain(by_content.values()) {
        for &i in &ids[1..] {
            let (a, b) = (find(&mut parent, ids[0]), find(&mut parent, i));
            if a != b {
                parent[a] = b;
            }
        }
    }

    let mut entries: Vec<(usize, DuplicateEntry)> = Vec::new();
    for (idx, f) in files.iter().enumerate() {
        let mut full = false;
        let mut name_only = false;
        let mut content_only = false;

        for &j in by_name.get(f.name.as_str()).into_iter().flatten() {
            let o = &files[j];
            if o.path == f.path {
                continue;
            }
            if o.hash == f.hash {
                full = true;
            } else {
                name_only = true;
            }
        }

        for &j in by_content.get(&f.hash).into_iter().flatten() {
            let o = &files[j];
            if o.path != f.path && o.name != f.name {
                content_only = true;
            }
        }

        let kind = if full {
            MatchType::Full
        } else if content_only {
            MatchType::Contents
        } else if name_only {
            MatchType::Name
        } else {
            continue;
        };

        let root = find(&mut parent, idx);
        entries.push((root, DuplicateEntry::new(f, kind, 0)));
    }

    let rank = |m: MatchType| match m {
        MatchType::Full => 0,
        MatchType::Contents => 1,
        MatchType::Name => 2,
    };
    let mut group_key = HashMap::<usize, (u8, String)>::new();
    for (root, e) in &entries {
        let key = (rank(e.match_type), e.file.name.to_lowercase());
        group_key
            .entry(*root)
            .and_modify(|k| {
                if key < *k {
                    *k = key.clone();
                }
            })
            .or_insert(key);
    }

    entries.sort_by(|(ra, a), (rb, b)| {
        group_key[ra]
            .cmp(&group_key[rb])
            .then(ra.cmp(rb))
            .then(rank(a.match_type).cmp(&rank(b.match_type)))
            .then_with(|| a.file.path.cmp(&b.file.path))
    });

    let mut number = 0;
    let mut last_root = None;
    entries
        .into_iter()
        .map(|(root, mut e)| {
            if last_root != Some(root) {
                number += 1;
                last_root = Some(root);
            }
            e.group = number;
            e
        })
        .collect()
}
