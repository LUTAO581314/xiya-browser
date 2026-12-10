//! Bounded extension resource archives for explicit team sharing.

use std::collections::HashSet;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use flate2::{bufread::GzDecoder, write::GzEncoder, Compression};
use serde::Deserialize;
use tar::{Archive, Builder, EntryType, Header};

const MAX_COMPRESSED: usize = 16 * 1024 * 1024;
const MAX_UNPACKED: u64 = 64 * 1024 * 1024;
const MAX_TAR_BYTES: u64 = 96 * 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
const MAX_PATH_BYTES: usize = 4096;
const MAX_PATH_DEPTH: usize = 32;
const MANIFEST: &str = "manifest.json";

#[derive(Default)]
struct Size {
    entries: usize,
    bytes: u64,
}

impl Size {
    fn add(&mut self, size: u64) -> Result<(), String> {
        if size > MAX_UNPACKED - self.bytes {
            return Err("扩展资源解包大小超过 64 MiB".to_string());
        }
        count_entry(&mut self.entries)?;
        self.bytes += size;
        Ok(())
    }
}

fn count_entry(count: &mut usize) -> Result<(), String> {
    if *count >= MAX_ENTRIES {
        return Err("扩展资源项超过 4096 个".to_string());
    }
    *count += 1;
    Ok(())
}

#[derive(Default)]
struct Compressed(Vec<u8>);

impl Write for Compressed {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_COMPRESSED - self.0.len() {
            return Err(io::Error::other("扩展压缩包超过 16 MiB"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn valid_component(name: &str) -> bool {
    if name.is_empty()
        || matches!(name, "." | "..")
        || name.ends_with([' ', '.'])
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*')
        })
    {
        return false;
    }
    let device = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        device.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    !["COM", "LPT"].iter().any(|prefix| {
        device.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

fn checked_relative(path: &str) -> Result<PathBuf, String> {
    if path.len() > MAX_PATH_BYTES {
        return Err("扩展资源路径过长".to_string());
    }
    let mut relative = PathBuf::new();
    for (depth, name) in path.split('/').enumerate() {
        if depth >= MAX_PATH_DEPTH || !valid_component(name) {
            return Err("扩展资源中包含不允许的路径".to_string());
        }
        relative.push(name);
    }
    Ok(relative)
}

fn is_link_or_reparse(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

fn checked_metadata(path: &Path) -> Result<Metadata, String> {
    let metadata = fs::symlink_metadata(path).map_err(|err| format!("读取扩展资源失败：{err}"))?;
    if is_link_or_reparse(&metadata) {
        return Err("扩展资源不能包含符号链接或重解析点".to_string());
    }
    Ok(metadata)
}

fn checked_member(root: &Path, path: &Path) -> Result<(), String> {
    let canonical = fs::canonicalize(path).map_err(|err| format!("确认扩展资源路径失败：{err}"))?;
    if !canonical.starts_with(root) {
        return Err("扩展资源路径超出目录".to_string());
    }
    Ok(())
}

fn open_source_file(path: &Path) -> Result<File, String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options
        .open(path)
        .map_err(|err| format!("打开扩展资源失败：{err}"))
}

#[derive(Deserialize)]
struct Manifest {
    manifest_version: u8,
    name: String,
    version: String,
}

fn validate_manifest(reader: impl Read) -> Result<(), String> {
    let meta: Manifest =
        serde_json::from_reader(reader).map_err(|err| format!("扩展 manifest.json 无效：{err}"))?;
    if !matches!(meta.manifest_version, 2 | 3)
        || meta.name.trim().is_empty()
        || meta.version.trim().is_empty()
    {
        return Err("扩展 manifest.json 的版本号或名称无效".to_string());
    }
    Ok(())
}

fn header(kind: EntryType, size: u64) -> Header {
    let mut header = Header::new_gnu();
    header.set_entry_type(kind);
    header.set_mode(if kind.is_dir() { 0o755 } else { 0o644 });
    header.set_size(size);
    header
}

type Pack = Builder<GzEncoder<Compressed>>;

fn pack_dir(
    root: &Path,
    dir: &Path,
    path_prefix: &str,
    size: &mut Size,
    archive: &mut Pack,
    found_manifest: &mut bool,
) -> Result<(), String> {
    let items = fs::read_dir(dir).map_err(|err| format!("列出扩展目录失败：{err}"))?;
    let mut children = items
        .take(MAX_ENTRIES - size.entries + 1)
        .collect::<io::Result<Vec<_>>>()
        .map_err(|err| format!("读取扩展资源项失败：{err}"))?;
    if children.len() > MAX_ENTRIES - size.entries {
        return Err("扩展资源项超过 4096 个".to_string());
    }
    children.sort_by_key(|entry| entry.file_name());
    for entry in children {
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "扩展资源路径不是 UTF-8".to_string())?;
        let archive_path = format!("{path_prefix}{name}");
        let relative = checked_relative(&archive_path)?;
        let source = entry.path();
        let metadata = checked_metadata(&source)?;
        checked_member(root, &source)?;
        if metadata.is_dir() {
            size.add(0)?;
            archive
                .append_data(&mut header(EntryType::Directory, 0), &relative, io::empty())
                .map_err(|err| format!("打包扩展目录失败：{err}"))?;
            pack_dir(
                root,
                &source,
                &format!("{archive_path}/"),
                size,
                archive,
                found_manifest,
            )?;
        } else if metadata.is_file() {
            let file = open_source_file(&source)?;
            let opened = file
                .metadata()
                .map_err(|err| format!("读取扩展资源元数据失败：{err}"))?;
            if !opened.is_file() || is_link_or_reparse(&opened) {
                return Err("扩展资源不是常规文件".to_string());
            }
            checked_member(root, &source)?;
            let len = opened.len();
            size.add(len)?;
            let mut data = file.take(len);
            let mut item_header = header(EntryType::Regular, len);
            let appended = if archive_path == MANIFEST {
                let mut manifest = Vec::new();
                data.read_to_end(&mut manifest)
                    .map_err(|err| format!("读取 manifest.json 失败：{err}"))?;
                validate_manifest(manifest.as_slice())?;
                if data.limit() != 0 {
                    return Err("打包过程中扩展资源发生变更，请重试".to_string());
                }
                *found_manifest = true;
                archive.append_data(&mut item_header, &relative, manifest.as_slice())
            } else {
                archive.append_data(&mut item_header, &relative, &mut data)
            };
            appended.map_err(|err| format!("打包扩展资源失败：{err}"))?;
            if data.limit() != 0 {
                return Err("打包过程中扩展资源发生变更，请重试".to_string());
            }
        } else {
            return Err("扩展资源包含非常规文件".to_string());
        }
    }
    Ok(())
}

pub(crate) fn pack_extension(root: &Path) -> Result<Vec<u8>, String> {
    if !checked_metadata(root)?.is_dir() {
        return Err("请选择解压后的扩展目录".to_string());
    }
    let root = fs::canonicalize(root).map_err(|err| format!("确认扩展目录失败：{err}"))?;
    let mut archive = Builder::new(GzEncoder::new(
        Compressed::default(),
        Compression::default(),
    ));
    let mut has_manifest = false;
    pack_dir(
        &root,
        &root,
        "",
        &mut Size::default(),
        &mut archive,
        &mut has_manifest,
    )?;
    if !has_manifest {
        return Err("扩展目录缺少 manifest.json".to_string());
    }
    let gzip = archive
        .into_inner()
        .map_err(|err| format!("完成扩展资源打包失败：{err}"))?;
    gzip.finish()
        .map(|bounded| bounded.0)
        .map_err(|err| format!("完成扩展资源压缩失败：{err}"))
}

fn ensure_directories(
    root: &Path,
    relative: &Path,
    disk_entries: &mut usize,
) -> Result<(), String> {
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err("扩展资源目录路径无效".to_string());
        };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.is_dir() && !is_link_or_reparse(&metadata) => {}
            Ok(_) => return Err("扩展资源目录与已有文件或链接冲突".to_string()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                count_entry(disk_entries)?;
                fs::create_dir(&current).map_err(|err| format!("创建扩展资源目录失败：{err}"))?;
            }
            Err(err) => return Err(format!("读取扩展资源目录失败：{err}")),
        }
        checked_member(root, &current)?;
    }
    Ok(())
}

fn unpack_into(bytes: &[u8], root: &Path) -> Result<(), String> {
    let mut archive = Archive::new(GzDecoder::new(bytes).take(MAX_TAR_BYTES + 1));
    let mut size = Size::default();
    let mut disk_entries = 0;
    let mut paths = HashSet::new();
    let mut has_manifest = false;
    let entries = archive
        .entries()
        .map_err(|err| format!("读取扩展归档失败：{err}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|err| format!("读取扩展归档项失败：{err}"))?;
        let kind = entry.header().entry_type();
        if !(kind.is_file() || kind.is_dir()) || (kind.is_dir() && entry.size() != 0) {
            return Err("扩展归档不能包含链接或特殊文件".to_string());
        }
        size.add(entry.size())?;
        let bytes = entry.path_bytes();
        let path = std::str::from_utf8(bytes.as_ref())
            .map_err(|_| "扩展资源路径不是 UTF-8".to_string())?;
        let path = if kind.is_dir() {
            path.strip_suffix('/').unwrap_or(path)
        } else {
            path
        };
        let path = checked_relative(path)?;
        if !paths.insert(path.clone()) {
            return Err("扩展归档包含重复路径".to_string());
        }
        if kind.is_dir() {
            ensure_directories(root, &path, &mut disk_entries)?;
            continue;
        }
        ensure_directories(
            root,
            path.parent().unwrap_or_else(|| Path::new("")),
            &mut disk_entries,
        )?;
        count_entry(&mut disk_entries)?;
        let output = root.join(&path);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&output)
            .map_err(|err| format!("创建扩展资源文件失败：{err}"))?;
        let copied =
            io::copy(&mut entry, &mut file).map_err(|err| format!("写入扩展资源失败：{err}"))?;
        if copied != entry.size() {
            return Err("扩展资源文件不完整".to_string());
        }
        has_manifest |= path == Path::new(MANIFEST);
    }

    // Drain tar padding to verify the gzip trailer and reject a second stream.
    let mut decoded = archive.into_inner();
    let mut padding = [0; 4096];
    loop {
        let count = decoded
            .read(&mut padding)
            .map_err(|err| format!("校验扩展归档失败：{err}"))?;
        if count == 0 {
            break;
        }
        if padding[..count].iter().any(|byte| *byte != 0) {
            return Err("扩展归档结束标记后包含额外数据".to_string());
        }
    }
    if decoded.limit() == 0 || !decoded.into_inner().get_ref().is_empty() {
        return Err("扩展归档包含超出限制的填充或额外压缩流".to_string());
    }
    if !has_manifest {
        return Err("扩展归档缺少根目录 manifest.json".to_string());
    }
    validate_manifest(open_source_file(&root.join(MANIFEST))?)
}

/// Create and verify a fresh staging directory. Callers own its lifetime after success.
pub(crate) fn unpack_extension(bytes: &[u8], destination: &Path) -> Result<(), String> {
    if bytes.is_empty() || bytes.len() > MAX_COMPRESSED {
        return Err("扩展压缩包为空或超过 16 MiB".to_string());
    }
    let name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| valid_component(name))
        .ok_or_else(|| "扩展临时目录名无效".to_string())?;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent =
        fs::canonicalize(parent).map_err(|err| format!("确认扩展临时目录位置失败：{err}"))?;
    let staging = parent.join(name);
    fs::create_dir(&staging).map_err(|err| format!("创建独立扩展临时目录失败：{err}"))?;
    let result = unpack_into(bytes, &staging);
    if result.is_err()
        && checked_metadata(&staging).is_ok_and(|metadata| metadata.is_dir())
        && fs::canonicalize(&staging)
            .is_ok_and(|actual| actual == staging && actual.starts_with(&parent))
    {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE_MANIFEST: &[u8] =
        br#"{"manifest_version":3,"name":"Test Extension","version":"1.0"}"#;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let base = std::env::temp_dir().canonicalize().unwrap();
            let root = base.join(format!(
                "xiya-extension-archive-test-{}",
                uuid::Uuid::new_v4()
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if fs::canonicalize(&self.0).is_ok_and(|path| path == self.0) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }

    fn archive_with(entries: &[(&str, EntryType, &[u8])]) -> Vec<u8> {
        let mut archive = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for &(name, kind, bytes) in entries {
            let mut item = header(kind, bytes.len() as u64);
            // Bypass Builder's input path validation to exercise our reader's checks.
            item.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
            item.set_cksum();
            archive.append(&item, bytes).unwrap();
        }
        archive.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn round_trips_nested_resources_without_overwriting_existing_output() {
        let fixture = Fixture::new();
        let input = fixture.0.join("input");
        let output = fixture.0.join("staging");
        let resources = input.join("内容");
        fs::create_dir_all(&resources).unwrap();
        fs::write(input.join(MANIFEST), EXAMPLE_MANIFEST).unwrap();
        let long_file = format!("{}.js", "本地".repeat(30));
        fs::write(resources.join(&long_file), b"fixture script").unwrap();

        let archive = pack_extension(&input).unwrap();
        unpack_extension(&archive, &output).unwrap();
        assert_eq!(fs::read(output.join(MANIFEST)).unwrap(), EXAMPLE_MANIFEST);
        assert_eq!(
            fs::read(output.join("内容").join(&long_file)).unwrap(),
            b"fixture script"
        );
        assert!(unpack_extension(&archive, &output).is_err());
        assert_eq!(fs::read(output.join(MANIFEST)).unwrap(), EXAMPLE_MANIFEST);
    }

    #[test]
    fn rejects_unsafe_entries_and_removes_only_failed_staging() {
        let fixture = Fixture::new();
        let output = fixture.0.join("staging");
        fs::write(fixture.0.join("outside"), b"keep").unwrap();
        for (name, kind) in [
            ("../outside", EntryType::Regular),
            ("scripts/../outside", EntryType::Regular),
            ("scripts\\outside", EntryType::Regular),
            ("resource:notes", EntryType::Regular),
            ("AUX.txt", EntryType::Regular),
            ("resource", EntryType::Symlink),
            ("resource", EntryType::Link),
            ("resource", EntryType::Fifo),
            ("manifest.json", EntryType::Regular),
        ] {
            let archive = archive_with(&[
                (MANIFEST, EntryType::Regular, EXAMPLE_MANIFEST),
                (name, kind, b""),
            ]);
            assert!(
                unpack_extension(&archive, &output).is_err(),
                "{name} {kind:?}"
            );
            assert!(!output.exists());
            assert_eq!(fs::read(fixture.0.join("outside")).unwrap(), b"keep");
        }
    }

    #[test]
    fn rejects_missing_manifest_and_noncanonical_gzip() {
        let fixture = Fixture::new();
        let output = fixture.0.join("staging");
        let archive =
            archive_with(&[("nested/manifest.json", EntryType::Regular, EXAMPLE_MANIFEST)]);
        assert!(unpack_extension(&archive, &output).is_err());
        assert!(!output.exists());
        let malformed = archive_with(&[(MANIFEST, EntryType::Regular, b"{}")]);
        assert!(unpack_extension(&malformed, &output).is_err());
        assert!(!output.exists());
        let mut valid = archive_with(&[(MANIFEST, EntryType::Regular, EXAMPLE_MANIFEST)]);
        valid.pop();
        assert!(unpack_extension(&valid, &output).is_err());
        assert!(!output.exists());
    }

    #[test]
    fn validates_size_and_entry_count_before_unpacking() {
        let mut size = Size::default();
        assert!(size.add(MAX_UNPACKED + 1).is_err());
        size.add(MAX_UNPACKED).unwrap();
        assert!(size.add(1).is_err());
        for _ in 1..MAX_ENTRIES {
            size.add(0).unwrap();
        }
        assert!(size.add(0).is_err());

        let fixture = Fixture::new();
        let mut disk_entries = MAX_ENTRIES - 1;
        assert!(
            ensure_directories(&fixture.0, Path::new("allowed/blocked"), &mut disk_entries)
                .is_err()
        );
        assert!(fixture.0.join("allowed").is_dir());
        assert!(!fixture.0.join("allowed/blocked").exists());
    }
}
