//! Portable workspace. The host data root and remote credentials are never traversed.
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap, fs::{self, File, Metadata, OpenOptions},
    io::{ErrorKind, Read}, path::{Component, Path, PathBuf},
};
use uuid::Uuid;

pub const MAX_TEXT: usize = 256 * 1024;
pub const MAX_NOTES: usize = 512;
pub const MAX_VISIBLE: usize = 12;
pub const MAX_ASSET: usize = 16 * 1024 * 1024;
pub const MAX_GROUPS: usize = 64;
const INDEX: &str = "workspace.json";
const REPARSE_POINT: u32 = 0x400;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Paper {
    #[default] Yellow, Blue, Green, Rose, Plain,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageSize {
    #[default] Fit, Compact, Title,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Meta {
    pub title: String,       // Plain display title. Empty means derive from the document.
    pub summary: String,     // Bounded first line used by the window selector, not telemetry.
    pub group: Option<Uuid>,
    pub open: bool,
    pub pinned: bool,
    pub trashed: bool,
    pub paper: Paper,
    // Ordinal among identical destinations; kept outside Markdown.
    pub image_sizes: BTreeMap<String, ImageSize>,
}
impl Meta {
    pub fn name(&self) -> &str {
        if !self.title.is_empty() { &self.title }
        else if !self.summary.is_empty() { &self.summary }
        else { "未命名便签" }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub version: u8,
    pub id: Uuid,
    pub name: String,
    pub groups: BTreeMap<Uuid, String>,
    pub notes: BTreeMap<Uuid, Meta>,
}
impl Catalog {
    fn new(name: String) -> Self {
        Self { version: 1, id: Uuid::new_v4(), name, groups: BTreeMap::new(), notes: BTreeMap::new() }
    }
    fn decode(bytes: &[u8]) -> Result<Self> {
        let out: Self = serde_json::from_slice(bytes)?;
        out.validate()?;
        Ok(out)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(self.version == 1 && !self.id.is_nil(), "不支持此便签工作区版本");
        ensure!(!self.name.trim().is_empty() && self.name.chars().count() <= 80, "工作区名称无效");
        ensure!(self.groups.len() <= MAX_GROUPS && self.notes.len() <= MAX_NOTES, "便签工作区索引超限");
        for (id, group) in &self.groups {
            ensure!(!id.is_nil() && !group.trim().is_empty() && group.chars().count() <= 64,
                "分组无效");
        }
        for (id, note) in &self.notes {
            ensure!(!id.is_nil() && note.title.chars().count() <= 80 && note.summary.chars().count() <= 80
                && note.group.is_none_or(|group| self.groups.contains_key(&group))
                && note.image_sizes.len() <= 128
                && note.image_sizes.keys().all(|key| key.len() <= 160)
                && (!note.trashed || !note.open), "便签索引不合法");
        }
        ensure!(self.notes.values().filter(|n| n.open).count() <= MAX_VISIBLE,
            "最多同时打开 12 张便签");
        Ok(())
    }
    pub fn remove_group(&mut self, group: Uuid) {
        self.groups.remove(&group);
        for note in self.notes.values_mut().filter(|note| note.group == Some(group)) {
            note.group = None;
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Visibility { Expanded, #[default] Hidden }
impl Visibility {
    pub fn shows(self,note:&Meta)->bool{
        self==Self::Expanded && note.open && !note.trashed
    }
}

#[derive(Debug)]
pub struct Workspace {
    pub root: PathBuf,
    pub catalog: Catalog,
    pub read_only: bool,
    // Exact bytes last read/written; an external edit is never silently treated as ours.
    written_index: Option<Vec<u8>>,
}

fn ordinary(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & REPARSE_POINT == 0
    }
    #[cfg(not(windows))]
    { !meta.file_type().is_symlink() }
}

fn ordinary_dir(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path).context("便签目录不可用，请重新定位")?;
    ensure!(ordinary(&meta) && meta.is_dir(), "便签目录不能是链接或重解析点");
    Ok(())
}

fn local_root(path: &Path) -> Result<()> {
    ensure!(path.is_absolute(), "便签需要本机绝对目录");
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use std::path::Prefix;
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        // GetDriveTypeW return values from winbase.h; don't import the unrelated
        // WindowsProgramming module into the shipping Windows feature set.
        const DRIVE_FIXED: u32 = 3;
        const DRIVE_REMOVABLE: u32 = 2;
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            bail!("不支持网络工作区");
        };
        ensure!(matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)), "不支持网络工作区");
        let root = path.ancestors().last().context("工作区根目录无效")?;
        let wide: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
        let kind = unsafe { GetDriveTypeW(wide.as_ptr()) };
        ensure!(matches!(kind, DRIVE_FIXED | DRIVE_REMOVABLE), "只支持普通本机磁盘工作区");
    }
    for dir in path.ancestors() { ordinary_dir(dir)?; }
    Ok(())
}

fn open_regular(path: &Path) -> Result<File> {
    let probe = fs::symlink_metadata(path)?;
    ensure!(ordinary(&probe) && probe.is_file(), "便签只读取普通文件，不跟随链接");
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts.open(path)?;
    let actual = file.metadata()?;
    ensure!(ordinary(&actual) && actual.is_file(), "便签文件类型无效");
    Ok(file)
}

pub fn bounded_file(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let file = open_regular(path)?;
    ensure!(file.metadata()?.len() <= limit as u64, "便签文件超过大小限制");
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "便签文件超过大小限制");
    Ok(bytes)
}

/// Capture imports never follow a network, device, or reparse path.
pub fn import_file(path: &Path) -> Result<Vec<u8>> {
    let parent = path.parent().context("没有图片所在目录")?;
    let name = path.file_name().and_then(|name| name.to_str()).context("图片文件名无效")?;
    ensure!(!name.contains(':') && !name.ends_with(['.', ' ']), "图片文件名无效");
    local_root(parent)?;
    bounded_file(path, MAX_ASSET)
}

fn optional(path: &Path, limit: usize) -> Result<Option<Vec<u8>>> {
    match bounded_file(path, limit) {
        Ok(data) => Ok(Some(data)),
        Err(error) if error.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == ErrorKind::NotFound) => Ok(None),
        Err(error) => Err(error),
    }
}

impl Workspace {
    /// Create only in an empty local directory. Opening an old workspace never calls this.
    pub fn create(root: PathBuf) -> Result<Self> {
        if !root.try_exists()? {
            local_root(root.parent().context("缺少工作区父目录")?)?;
            fs::create_dir(&root)?;
        }
        local_root(&root)?;
        ensure!(fs::read_dir(&root)?.next().is_none(), "新工作区必须是空文件夹");
        let name = root.file_name().and_then(|p| p.to_str()).filter(|p| !p.trim().is_empty())
            .unwrap_or("便签").chars().take(80).collect();
        let catalog = Catalog::new(name);
        for sub in ["notes", "assets", ".recovery"] { fs::create_dir(root.join(sub))?; }
        let mut work = Self { root, catalog, read_only: false, written_index: None };
        work.save_index()?;
        Ok(work)
    }

    pub fn open(root: PathBuf, expected: Option<Uuid>) -> Result<Self> {
        local_root(&root)?;
        for sub in ["notes", "assets", ".recovery"] { ordinary_dir(&root.join(sub))?; }
        let written_index = optional(&root.join(INDEX), 4 * 1024 * 1024)?;
        let (mut catalog, read_only) = match written_index.as_deref().map(Catalog::decode) {
            Some(Ok(catalog)) => (catalog, false),
            _ => {
                // Corrupt metadata must not erase the contents. Expose recovered documents read-only.
                let backup = optional(&root.join(".recovery").join(INDEX), 4 * 1024 * 1024)?;
                let mut recovery = if let Some(catalog) = backup.as_deref().and_then(|raw| Catalog::decode(raw).ok()) {
                    catalog
                } else {
                    let mut index = Catalog::new("便签（只读恢复）".into());
                    if let Some(id) = expected { index.id = id; }
                    index
                };
                for file in fs::read_dir(root.join("notes"))?.take(MAX_NOTES * 2) {
                    let Ok(file) = file else { continue; };
                    let path = file.path();
                    if path.extension().is_none_or(|e| !e.eq_ignore_ascii_case("md")) { continue; }
                    let Some(id) = path.file_stem().and_then(|f| f.to_str()).and_then(|f| Uuid::parse_str(f).ok()) else { continue; };
                    if recovery.notes.len() < MAX_NOTES && fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && ordinary(&m)) {
                        recovery.notes.entry(id).or_default();
                    }
                }
                recovery.name = "便签（只读恢复）".into();
                (recovery, true)
            }
        };
        ensure!(expected.is_none_or(|id| id == catalog.id), "位置上的便签工作区与登记 ID 不符");
        if read_only {
            // Recovery is a catalogue of originals, not a request to pop up old contents.
            for note in catalog.notes.values_mut() { note.open = false; }
        }
        Ok(Self { root, catalog, read_only, written_index })
    }

    pub fn ensure_writable(&self) -> Result<()> {
        ensure!(!self.read_only, "当前便签工作区只读；可备份并恢复原文");
        local_root(&self.root)?;
        Ok(())
    }

    pub fn save_index(&mut self) -> Result<()> {
        self.ensure_writable()?;
        self.catalog.validate()?;
        let bytes = serde_json::to_vec_pretty(&self.catalog)?;
        if self.written_index.as_ref() == Some(&bytes) { return Ok(()); }
        let path = self.root.join(INDEX);
        let current = optional(&path, 4 * 1024 * 1024)?;
        ensure!(current == self.written_index, "工作区索引已被外部修改；本次未覆盖");
        if let Some(old) = current {
            let backup = self.root.join(".recovery");
            ordinary_dir(&backup)?;
            ensure_safe_target(&backup.join(INDEX))?;
            crate::store::atomic(&backup.join(INDEX), &old)?;
            crate::store::atomic(&path, &bytes)?;
        } else {
            crate::store::atomic_new(&path, &bytes)?;
        }
        self.written_index = Some(bytes);
        Ok(())
    }

    pub fn new_note(&mut self, group: Option<Uuid>) -> Result<Uuid> {
        self.ensure_writable()?;
        ensure!(self.catalog.notes.len() < MAX_NOTES, "工作区最多支持 512 张便签");
        ensure!(self.catalog.notes.values().filter(|m| m.open).count() < MAX_VISIBLE, "先关闭一张已打开便签");
        let id = Uuid::new_v4();
        let path = note_path(&self.root, id)?;
        crate::store::atomic_new(&path, b"")?;
        self.catalog.notes.insert(id, Meta { group, open: true, ..Meta::default() });
        if let Err(err) = self.save_index() {
            self.catalog.notes.remove(&id);
            // Only our empty file is unindexed. Do not delete it if an outside editor touched it.
            return Err(err);
        }
        Ok(id)
    }

    /// A copy for the owner, never a transfer or import of other product data.
    pub fn backup_to(&self, destination: &Path) -> Result<PathBuf> {
        local_root(destination)?;
        for part in ["notes", "assets", ".recovery"] { ordinary_dir(&self.root.join(part))?; }
        let base = tempfile::Builder::new().prefix("pa-notes-").tempdir_in(destination)?;
        let result = destination.join(format!("PA-Notes-{}", Uuid::new_v4()));
        let root = base.path();
        let index = self.root.join(INDEX);
        if let Some(raw) = optional(&index, 4 * 1024 * 1024)? {
            crate::store::atomic_new(&root.join(INDEX), &raw)?;
        }
        let mut count = 0usize;
        let mut total = 0u64;
        for sub in ["notes", "assets", ".recovery"] {
            fs::create_dir(root.join(sub))?;
            for entry in fs::read_dir(self.root.join(sub))? {
                let entry = entry?;
                let metadata = fs::symlink_metadata(entry.path())?;
                if !metadata.is_file() || !ordinary(&metadata) { continue; }
                count += 1;
                total = total.saturating_add(metadata.len());
                ensure!(count <= 4096 && total <= 512 * 1024 * 1024, "工作区超出应用内备份上限；可从资源管理器手动备份");
                let mut source = open_regular(&entry.path())?;
                let mut target = OpenOptions::new().create_new(true).write(true).open(root.join(sub).join(entry.file_name()))?;
                let copied = std::io::copy(&mut Read::by_ref(&mut source).take(metadata.len() + 1), &mut target)?;
                ensure!(copied == metadata.len(), "备份时文件发生变化");
                target.sync_all()?;
            }
        }
        fs::rename(root, &result)?;
        Ok(result)
    }
}

fn ensure_safe_target(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) => ensure!(ordinary(&m) && m.is_file(), "不能替换链接或非普通文件"),
        Err(ref err) if err.kind() == ErrorKind::NotFound => (),
        Err(err) => return Err(err.into()),
    }
    Ok(())
}

fn note_path(root: &Path, id: Uuid) -> Result<PathBuf> {
    local_root(root)?;
    let dir = root.join("notes");
    ordinary_dir(&dir)?;
    Ok(dir.join(format!("{id}.md")))
}

pub fn read_note(root: &Path, id: Uuid) -> Result<String> {
    let path = note_path(root, id)?;
    String::from_utf8(bounded_file(&path, MAX_TEXT)?).context("便签不是有效的 UTF-8")
}

pub fn save_note(root: &Path, id: Uuid, expected: &str, next: &str) -> Result<()> {
    ensure!(next.len() <= MAX_TEXT, "单张便签最大 256 KiB");
    let path = note_path(root, id)?;
    let current = bounded_file(&path, MAX_TEXT)?;
    if current == next.as_bytes() { return Ok(()); }
    ensure!(current == expected.as_bytes(), "便签已被外部修改；本次未覆盖");
    let recovery = root.join(".recovery");
    ordinary_dir(&recovery)?;
    let prior = recovery.join(format!("{id}.previous.md"));
    ensure_safe_target(&prior)?;
    crate::store::atomic(&prior, &current)?;
    ensure!(bounded_file(&path, MAX_TEXT)? == current, "写入前便签变化；原稿仍保留");
    crate::store::atomic(&path, next.as_bytes())
}

pub fn save_recovery(app_root: &Path, ws: Uuid, id: Uuid, next: &str) -> Result<()> {
    ensure!(next.len() <= MAX_TEXT, "恢复稿超限");
    let base = app_root.join("Notes").join("Recovery");
    fs::create_dir_all(&base)?;
    local_root(&base)?;
    let path = base.join(format!("{ws}-{id}.md"));
    ensure_safe_target(&path)?;
    crate::store::atomic(&path, next.as_bytes())
}

pub fn pending_recovery(app_root: &Path, ws: Uuid, id: Uuid) -> Result<Option<String>> {
    let base = app_root.join("Notes").join("Recovery");
    if !base.try_exists()? { return Ok(None); }
    local_root(&base)?;
    optional(&base.join(format!("{ws}-{id}.md")), MAX_TEXT)?
        .map(|bytes| String::from_utf8(bytes).context("便签恢复稿无效")).transpose()
}

pub fn clear_recovery(app_root: &Path, ws: Uuid, id: Uuid, version: &str) -> Result<()> {
    let base = app_root.join("Notes").join("Recovery");
    if !base.try_exists()? { return Ok(()); }
    local_root(&base)?;
    let path = base.join(format!("{ws}-{id}.md"));
    if optional(&path, MAX_TEXT)?.as_deref() == Some(version.as_bytes()) { fs::remove_file(path)?; }
    Ok(())
}

pub fn asset_file(root: &Path, relative: &str) -> Result<PathBuf> {
    // Documents live below notes/, so only our sibling assets directory is accepted.
    let mut components = Path::new(relative).components();
    ensure!(matches!(components.next(), Some(Component::ParentDir))
        && matches!(components.next(), Some(Component::Normal(part)) if part == "assets"), "此图不在本工作区附件目录");
    let Some(Component::Normal(name)) = components.next() else { bail!("图片文件名无效"); };
    ensure!(components.next().is_none(), "图片路径超出附件目录");
    let filename = name.to_str().context("图片文件名无效")?;
    ensure!(filename.len() <= 128 && !filename.contains(':') && !filename.ends_with(['.', ' ']), "图片文件名无效");
    let ext = Path::new(name).extension().and_then(|s| s.to_str()).unwrap_or("");
    ensure!(["png","jpg","jpeg"].iter().any(|candidate| ext.eq_ignore_ascii_case(candidate)),
        "首版只显示本地 PNG 和 JPEG");
    local_root(root)?;
    let assets = root.join("assets");
    ordinary_dir(&assets)?;
    Ok(assets.join(name))
}

pub fn insert_asset(root: &Path, bytes: &[u8], extension: &str, authorized: impl Fn() -> bool) -> Result<String> {
    use sha2::{Digest, Sha256};
    ensure!(bytes.len() <= MAX_ASSET && matches!(extension, "png" | "jpg"), "图片超限或格式不支持");
    local_root(root)?;
    let assets = root.join("assets");
    ordinary_dir(&assets)?;
    let mut name = String::with_capacity(68);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for byte in Sha256::digest(bytes).iter().copied() {
        name.push(char::from(HEX[usize::from(byte >> 4)]));
        name.push(char::from(HEX[usize::from(byte & 15)]));
    }
    name.push('.');
    name.push_str(extension);
    let path = assets.join(&name);
    let reuse = || -> Result<bool> {
        let mut file = match open_regular(&path) {
            Ok(f) => f,
            Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == ErrorKind::NotFound) => return Ok(false),
            Err(e) => return Err(e),
        };
        ensure!(file.metadata()?.len() == bytes.len() as u64, "已有附件校验失败");
        let mut chunk = [0; 32 * 1024];
        for original in bytes.chunks(chunk.len()) {
            let copy = &mut chunk[..original.len()];
            file.read_exact(copy)?;
            ensure!(&*copy == original, "已有附件校验失败");
        }
        ensure!(file.read(&mut chunk[..1])? == 0, "已有附件校验失败");
        Ok(true)
    };
    ensure!(authorized(), "附件导入已取消");
    if !reuse()? {
        let mut file = tempfile::NamedTempFile::new_in(&assets)?;
        use std::io::Write;
        file.write_all(bytes)?;
        file.as_file().sync_all()?;
        ensure!(authorized(), "附件导入已取消");
        if file.persist_noclobber(&path).is_err() {
            ensure!(reuse()?, "不能保存工作区图片");
        }
    }
    Ok(format!("../assets/{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hide_all_includes_pins_without_changing_open_or_pin_preferences(){
        let ordinary=Meta{open:true,..Default::default()};
        let pinned=Meta{open:true,pinned:true,..Default::default()};
        let closed=Meta{open:false,pinned:true,..Default::default()};
        let trash=Meta{open:false,pinned:true,trashed:true,..Default::default()};
        for note in [&ordinary,&pinned,&closed,&trash]{assert!(!Visibility::Hidden.shows(note));}
        assert!(Visibility::Expanded.shows(&ordinary));
        assert!(Visibility::Expanded.shows(&pinned));
        assert!(!Visibility::Expanded.shows(&closed) && !Visibility::Expanded.shows(&trash));
        assert!(pinned.open && pinned.pinned && closed.pinned);
    }

    #[test]
    fn notes_are_portable_and_external_file_never_replaced() {
        let temp = tempfile::tempdir().unwrap();
        let mut ws = Workspace::create(temp.path().join("working")).unwrap();
        let id = ws.new_note(None).unwrap();
        let catalog_id = ws.catalog.id;
        let path = ws.root.clone();
        save_note(&path, id, "", "旧").unwrap();
        save_note(&path, id, "旧", "新").unwrap();
        assert_eq!(read_note(&path, id).unwrap(), "新");
        assert_eq!(fs::read_to_string(path.join(".recovery").join(format!("{id}.previous.md"))).unwrap(), "旧");
        fs::write(path.join("notes").join(format!("{id}.md")), "外部").unwrap();
        assert!(save_note(&path, id, "新", "本地草稿").is_err());
        assert_eq!(read_note(&path, id).unwrap(), "外部");
        let copy = ws.backup_to(temp.path()).unwrap();
        assert_eq!(Workspace::open(copy.clone(), Some(catalog_id)).unwrap().catalog, ws.catalog);
        assert_eq!(read_note(&copy, id).unwrap(), "外部");
    }

    #[test]
    #[cfg(windows)]
    fn exclusive_editor_lock_preserves_original_and_can_leave_recovery() {
        use std::os::windows::fs::OpenOptionsExt;
        let scratch=tempfile::tempdir().unwrap();
        let mut workspace=Workspace::create(scratch.path().join("locked")).unwrap();
        let id=workspace.new_note(None).unwrap();
        save_note(&workspace.root,id,"","original").unwrap();
        let path=note_path(&workspace.root,id).unwrap();
        let held=OpenOptions::new().read(true).share_mode(0).open(path).unwrap();
        assert!(save_note(&workspace.root,id,"original","draft").is_err());
        save_recovery(scratch.path(),workspace.catalog.id,id,"draft").unwrap();
        drop(held);
        assert_eq!(read_note(&workspace.root,id).unwrap(),"original");
        assert_eq!(pending_recovery(scratch.path(),workspace.catalog.id,id).unwrap().as_deref(),Some("draft"));
    }

    #[test]
    fn no_silent_reinitialization_or_escaping_asset() {
        let temp = tempfile::tempdir().unwrap();
        let mut ws = Workspace::create(temp.path().join("test")).unwrap();
        let id = ws.new_note(None).unwrap();
        let root = ws.root.clone();
        assert!(Workspace::open(temp.path().join("missing"), None).is_err());
        assert!(asset_file(&root, "../assets/../../outside.png").is_err());
        assert!(asset_file(&root, "https://example.invalid/secret.png").is_err());
        assert!(asset_file(&root, "../assets/private.png:stream").is_err());
        assert!(asset_file(&root, "../assets/good.png").is_ok());
        fs::write(root.join(INDEX), "{broken").unwrap();
        let recovered = Workspace::open(root.clone(), Some(ws.catalog.id)).unwrap();
        assert!(recovered.read_only && recovered.catalog.notes.contains_key(&id));
        assert_eq!(fs::read_to_string(root.join(INDEX)).unwrap(), "{broken");
        assert!(ws.save_index().is_ok(), "unchanged working copy has no write to make");
    }
}
