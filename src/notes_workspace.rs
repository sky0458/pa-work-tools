//! Portable workspace. The host data root and remote credentials are never traversed.
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap,BTreeSet}, fs::{self, File, Metadata, OpenOptions},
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
            atomic_local(&backup.join(INDEX), &old)?;
            atomic_local(&path, &bytes)?;
        } else {
            atomic_new_local(&path, &bytes)?;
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
        atomic_new_local(&path, b"")?;
        self.catalog.notes.insert(id, Meta { group, open: true, ..Meta::default() });
        if let Err(err) = self.save_index() {
            self.catalog.notes.remove(&id);
            // Only our empty file is unindexed. Do not delete it if an outside editor touched it.
            return Err(err);
        }
        Ok(id)
    }

    /// Only explicitly selected, already trashed notes in this exact
    /// workspace may be removed. All originals are staged on their own
    /// volume before committing the index; assets are never enumerated.
    pub fn purge(&mut self,app_root:&Path,ids:&[Uuid])->Result<PurgeReport>{
        self.ensure_writable()?;
        let selected:BTreeSet<_>=ids.iter().copied().collect();
        ensure!(!selected.is_empty()&&selected.len()==ids.len()&&selected.len()<=MAX_NOTES,
            "永久删除的便签选择无效");
        ensure!(selected.iter().all(|id|self.catalog.notes.get(id).is_some_and(|m|m.trashed&&!m.open)),
            "仅可永久删除当前工作区回收区中已关闭的便签");
        let index=self.root.join(INDEX);
        ensure!(optional(&index,4*1024*1024)?==self.written_index,"工作区索引已被外部修改；未删除");
        let backup=self.root.join(".recovery").join(INDEX);
        local_root(backup.parent().context("恢复目录无效")?)?;
        ensure_safe_target(&backup)?;
        let old_backup=optional(&backup,4*1024*1024)?;
        let mut next=self.catalog.clone();
        for id in &selected{next.notes.remove(id);}
        next.validate()?;
        let new_index=serde_json::to_vec_pretty(&next)?;
        let recovery=app_root.join("Notes").join("Recovery");
        let has_recovery=match fs::symlink_metadata(&recovery){
            Ok(meta)=>{ensure!(ordinary(&meta)&&meta.is_dir(),"应用恢复目录不安全");local_root(&recovery)?;true},
            Err(e) if e.kind()==ErrorKind::NotFound=>false,
            Err(e)=>return Err(e.into()),
        };
        let mut files=Vec::new();
        for id in &selected{
            files.push(note_path(&self.root,*id)?);
            files.push(self.root.join(".recovery").join(format!("{id}.previous.md")));
            if has_recovery{files.push(recovery.join(format!("{}-{id}.md",self.catalog.id)));}
        }
        for path in &files{
            local_root(path.parent().context("便签目录无效")?)?;
            ensure_safe_target(path)?;
        }
        let mut stage=PurgeStage::new();
        for path in &files{
            if let Err(error)=stage.stage(path){
                let retained=stage.rollback();
                if retained{bail!("无法删除；部分暂存原稿仍在 .pa-notes-purge-*，请勿删除该目录");}
                return Err(error.context("无法暂存所选便签；原记录及文件已保留"));
            }
        }
        let mut backup_changed=false;
        let result=(||->Result<()>{
            // Recheck both authoritative index and its recovery copy
            // immediately before committing. No stale external overwrite.
            ensure!(optional(&index,4*1024*1024)?==self.written_index,"暂存期间索引已变化");
            ensure!(optional(&backup,4*1024*1024)?==old_backup,"暂存期间恢复索引已变化");
            ensure_safe_target(&backup)?;
            if old_backup.is_some(){atomic_local(&backup,&new_index)?;}
            else{atomic_new_local(&backup,&new_index)?;}
            backup_changed=true;
            ensure!(optional(&index,4*1024*1024)?==self.written_index,"提交前索引已变化");
            ensure_safe_target(&index)?;
            atomic_local(&index,&new_index)?;
            Ok(())
        })();
        if let Err(error)=result{
            // Restore only our own new bytes; never clobber an outside
            // writer that changed the recovery copy after our commit.
            let mut backup_restored=true;
            if backup_changed{
                backup_restored=optional(&backup,4*1024*1024).is_ok_and(|bytes|bytes.as_deref()==Some(new_index.as_slice()))&&
                    match old_backup.as_ref(){
                        Some(bytes)=>atomic_local(&backup,bytes).is_ok(),
                        None=>fs::remove_file(&backup).is_ok(),
                    };
            }
            let retained=stage.rollback();
            if retained||!backup_restored{
                bail!("索引未提交；暂存原稿或恢复索引需要手动检查，未清除暂存原稿");
            }
            return Err(error.context("索引未提交；所选便签已原位恢复"));
        }
        self.catalog=next;
        self.written_index=Some(new_index);
        let residual=stage.finish();
        Ok(PurgeReport{count:selected.len(),residual})
    }

    /// A copy for the owner, never a transfer or import of other product data.
    pub fn backup_to(&self, destination: &Path) -> Result<PathBuf> {
        local_root(destination)?;
        for part in ["notes", "assets", ".recovery"] { ordinary_dir(&self.root.join(part))?; }
        let base = tempfile::Builder::new().prefix("pa-notes-").tempdir_in(local_fs_path(destination)?)?;
        let result = destination.join(format!("PA-Notes-{}", Uuid::new_v4()));
        let root = base.path();
        let index = self.root.join(INDEX);
        if let Some(raw) = optional(&index, 4 * 1024 * 1024)? {
            atomic_new_local(&root.join(INDEX), &raw)?;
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

#[derive(Debug,PartialEq,Eq)]
pub struct PurgeReport{pub count:usize,pub residual:bool}

struct PurgeStage{
    token:Uuid,
    dirs:BTreeMap<PathBuf,PathBuf>,
    files:Vec<(PathBuf,PathBuf)>,
}
impl PurgeStage{
    fn new()->Self{Self{token:Uuid::new_v4(),dirs:BTreeMap::new(),files:Vec::new()}}
    fn stage(&mut self,path:&Path)->Result<()>{
        let parent=path.parent().context("暂存目录无效")?;
        local_root(parent)?;
        let meta=match fs::symlink_metadata(path){
            Ok(meta)=>meta,
            Err(e) if e.kind()==ErrorKind::NotFound=>return Ok(()),
            Err(e)=>return Err(e.into()),
        };
        ensure!(ordinary(&meta)&&meta.is_file(),"不能永久删除链接或非普通文件");
        let dir=if let Some(dir)=self.dirs.get(parent){dir.clone()}else{
            let dir=parent.join(format!(".pa-notes-purge-{}",self.token));
            fs::create_dir(&dir)?;
            self.dirs.insert(parent.to_owned(),dir.clone());dir
        };
        local_root(&dir)?;
        let to=dir.join(path.file_name().context("暂存文件名无效")?);
        move_unoccupied(path,&to)?;
        self.files.push((path.to_owned(),to));
        Ok(())
    }
    fn rollback(self)->bool{
        let mut retained=false;
        for (from,to) in self.files.iter().rev(){
            if local_root(from.parent().unwrap()).is_err()||local_root(to.parent().unwrap()).is_err()||
                ensure_safe_target(to).is_err()||move_unoccupied(to,from).is_err(){retained=true;}
        }
        for dir in self.dirs.values(){
            if local_root(dir).is_err()||fs::remove_dir(dir).is_err(){retained=true;}
        }
        retained
    }
    fn finish(self)->bool{
        let mut residual=false;
        for (_,to) in &self.files{
            if local_root(to.parent().unwrap()).is_err()||ensure_safe_target(to).is_err()||
                fs::remove_file(to).is_err(){residual=true;}
        }
        for dir in self.dirs.values(){
            if local_root(dir).is_err()||fs::remove_dir(dir).is_err(){residual=true;}
        }
        residual
    }
}
fn move_unoccupied(from:&Path,to:&Path)->Result<()>{
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::MoveFileW;
        let from:Vec<u16>=local_fs_path(from)?.as_os_str().encode_wide().chain([0]).collect();
        let to:Vec<u16>=local_fs_path(to)?.as_os_str().encode_wide().chain([0]).collect();
        // MoveFileW never replaces an occupied destination. Both paths
        // belong to the same local parent/volume, also on rollback.
        // The extended-length path avoids MAX_PATH even when the application
        // has no longPathAware manifest. Do not canonicalize through links.
        if unsafe{MoveFileW(from.as_ptr(),to.as_ptr())}==0{return Err(std::io::Error::last_os_error().into());}
    }
    #[cfg(not(windows))]
    {
        // Nonshipping host fallback; link/create is non-clobbering.
        fs::hard_link(from,to)?;
        if let Err(e)=fs::remove_file(from){let _=fs::remove_file(to);return Err(e.into());}
    }
    Ok(())
}

/// Share the same extended local path for native non-clobbering moves
/// and tempfile persistence (which also calls Win32 directly). Rust std's
/// filesystem operations already handle long paths; these two paths must
/// not lose that protection. Application recovery names contain TWO UUIDs.
#[cfg(windows)]
fn local_fs_path(path:&Path)->Result<PathBuf>{
    use std::{ffi::OsString,os::windows::ffi::OsStrExt,path::Prefix};
    let absolute=std::path::absolute(path)?;
    let Some(Component::Prefix(prefix))=absolute.components().next()else{bail!("暂存路径不是本机磁盘");};
    let wide=match prefix.kind(){
        Prefix::VerbatimDisk(_)=>absolute.as_os_str().to_owned(),
        Prefix::Disk(_)=>{
            // An extended namespace does not apply legacy trailing-dot/space
            // aliases. Refuse ambiguous input instead of moving a different
            // file. All generated note/recovery names satisfy this.
            ensure!(absolute.components().all(|part|match part{
                Component::Normal(name)=>!name.encode_wide().last().is_some_and(|u|u==46||u==32),
                _=>true,
            }),"暂存路径含不明确的尾部点或空格");
            let mut path=OsString::from(r"\\?\");
            path.push(absolute.as_os_str());
            path
        }
        _=>bail!("暂存路径不是本机磁盘"),
    };
    Ok(PathBuf::from(wide))
}
#[cfg(not(windows))]
fn local_fs_path(path:&Path)->Result<PathBuf>{Ok(path.to_owned())}

fn atomic_local(path:&Path,bytes:&[u8])->Result<()>{
    crate::store::atomic(&local_fs_path(path)?,bytes)
}
fn atomic_new_local(path:&Path,bytes:&[u8])->Result<()>{
    crate::store::atomic_new(&local_fs_path(path)?,bytes)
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
    atomic_local(&prior, &current)?;
    ensure!(bounded_file(&path, MAX_TEXT)? == current, "写入前便签变化；原稿仍保留");
    atomic_local(&path, next.as_bytes())
}

pub fn save_recovery(app_root: &Path, ws: Uuid, id: Uuid, next: &str) -> Result<()> {
    ensure!(next.len() <= MAX_TEXT, "恢复稿超限");
    let base = app_root.join("Notes").join("Recovery");
    fs::create_dir_all(&base)?;
    local_root(&base)?;
    let path = base.join(format!("{ws}-{id}.md"));
    ensure_safe_target(&path)?;
    atomic_local(&path, next.as_bytes())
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
        let mut file = tempfile::NamedTempFile::new_in(local_fs_path(&assets)?)?;
        use std::io::Write;
        file.write_all(bytes)?;
        file.as_file().sync_all()?;
        ensure!(authorized(), "附件导入已取消");
        if file.persist_noclobber(local_fs_path(&path)?).is_err() {
            ensure!(reuse()?, "不能保存工作区图片");
        }
    }
    Ok(format!("../assets/{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn purge_only_confirmed_trash_and_its_recovery_keeps_shared_assets(){
        let temp=tempfile::tempdir().unwrap();
        let root=temp.path().join("workspace");
        let mut w=Workspace::create(root.clone()).unwrap();
        let app=temp.path().join("app");fs::create_dir(&app).unwrap();
        let ids=(0..4).map(|_|w.new_note(None).unwrap()).collect::<Vec<_>>();
        for id in &ids[..3]{let m=w.catalog.notes.get_mut(id).unwrap();m.open=false;m.trashed=true;}
        w.save_index().unwrap();
        let asset=root.join("assets").join("shared.png");fs::write(&asset,b"shared-synthetic").unwrap();
        for &id in &ids{
            save_note(&root,id,"","![shared](../assets/shared.png)").unwrap();
            save_recovery(&app,w.catalog.id,id,"draft").unwrap();
        }
        let ws=w.catalog.id;
        assert!(w.purge(&app,&[ids[0],ids[3]]).is_err());
        assert!(w.purge(&app,&[ids[0],ids[0]]).is_err());
        let saved=fs::read(root.join(INDEX)).unwrap();
        let mut outside=saved.clone();outside.push(b' ');
        fs::write(root.join(INDEX),&outside).unwrap();
        assert!(w.purge(&app,&ids[..2]).is_err());
        for &id in &ids[..2]{assert!(note_path(&root,id).unwrap().exists());}
        assert_eq!(fs::read(root.join(INDEX)).unwrap(),outside);
        fs::write(root.join(INDEX),&saved).unwrap();
        let report=w.purge(&app,&ids[..2]).unwrap();
        assert_eq!(report,PurgeReport{count:2,residual:false});
        for &id in &ids[..2]{
            assert!(!note_path(&root,id).unwrap().exists());
            assert!(!root.join(".recovery").join(format!("{id}.previous.md")).exists());
            assert_eq!(pending_recovery(&app,ws,id).unwrap(),None);
        }
        for &id in &ids[2..]{
            assert!(read_note(&root,id).unwrap().contains("shared.png"));
            assert_eq!(pending_recovery(&app,ws,id).unwrap().as_deref(),Some("draft"));
        }
        assert_eq!(fs::read(asset).unwrap(),b"shared-synthetic");
        let restored=Workspace::open(root.clone(),Some(ws)).unwrap();
        assert_eq!(restored.catalog.notes.len(),2);
        let backup=Catalog::decode(&fs::read(root.join(".recovery").join(INDEX)).unwrap()).unwrap();
        assert!(ids[..2].iter().all(|id|!backup.notes.contains_key(id)));
    }
    #[cfg(windows)]
    #[test]
    fn purge_locked_second_document_rolls_back_first_and_keeps_index(){
        use std::os::windows::fs::OpenOptionsExt;
        let temp=tempfile::tempdir().unwrap();
        let root=temp.path().join("workspace");
        let mut w=Workspace::create(root.clone()).unwrap();
        let app=temp.path().join("app");fs::create_dir(&app).unwrap();
        let mut ids=vec![w.new_note(None).unwrap(),w.new_note(None).unwrap()];ids.sort();
        for &id in &ids{
            let m=w.catalog.notes.get_mut(&id).unwrap();m.open=false;m.trashed=true;
            save_note(&root,id,"","original").unwrap();
        }
        w.save_index().unwrap();
        let index=fs::read(root.join(INDEX)).unwrap();
        let locked=OpenOptions::new().read(true).share_mode(0).open(note_path(&root,ids[1]).unwrap()).unwrap();
        assert!(w.purge(&app,&ids).is_err());
        drop(locked);
        assert_eq!(fs::read(root.join(INDEX)).unwrap(),index);
        for id in ids{assert_eq!(read_note(&root,id).unwrap(),"original");}
        assert_eq!(w.catalog.notes.len(),2);
    }

    #[cfg(windows)]
    #[test]
    fn purge_long_local_recovery_paths_no_clobber_and_selected_only(){
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::MoveFileW;
        let temp=tempfile::tempdir().unwrap();
        let base=temp.path().join("a".repeat(88)).join("b".repeat(88)).join("c".repeat(55));
        fs::create_dir_all(&base).unwrap();
        let original=base.join("source.md");let moved=base.join("destination.md");
        fs::write(&original,b"synthetic").unwrap();
        let from:Vec<u16>=original.as_os_str().encode_wide().chain([0]).collect();
        let to:Vec<u16>=moved.as_os_str().encode_wide().chain([0]).collect();
        assert!(from.len()>260&&to.len()>260);
        // Observe the old API call under the runner's actual long-path
        // policy, never rely on its failure to guarantee the new behavior.
        let legacy=unsafe{MoveFileW(from.as_ptr(),to.as_ptr())};
        if legacy!=0{
            println!("NOTES PURGE LONG PATH: legacy raw Win32 unexpectedly supported this host policy ({} UTF16); new explicit path still required on 1809 policies",to.len());
            move_unoccupied(&moved,&original).unwrap();
        }else{
            println!("NOTES PURGE LONG PATH: legacy raw Win32 error {:?} at {} UTF16; retained source",std::io::Error::last_os_error().raw_os_error(),to.len());
            assert_eq!(fs::read(&original).unwrap(),b"synthetic");
        }
        fs::write(&moved,b"occupied").unwrap();
        assert!(move_unoccupied(&original,&moved).is_err());
        assert_eq!(fs::read(&original).unwrap(),b"synthetic");
        assert_eq!(fs::read(&moved).unwrap(),b"occupied");
        fs::remove_file(&moved).unwrap();
        move_unoccupied(&original,&moved).unwrap();
        assert!(!original.exists());assert_eq!(fs::read(&moved).unwrap(),b"synthetic");
        let root=base.join("workspace");
        let app=base.join("application");fs::create_dir(&app).unwrap();
        let mut w=Workspace::create(root.clone()).unwrap();
        let a=w.new_note(None).unwrap();let b=w.new_note(None).unwrap();
        let image=insert_asset(&root,b"synthetic-long-path-image","png",||true).unwrap();
        assert_eq!(insert_asset(&root,b"synthetic-long-path-image","png",||true).unwrap(),image);
        let body=format!("![shared]({image})");
        for id in [a,b]{let m=w.catalog.notes.get_mut(&id).unwrap();m.trashed=true;m.open=false;
            save_note(&root,id,"",&body).unwrap();save_recovery(&app,w.catalog.id,id,"draft").unwrap();}
        w.save_index().unwrap();
        let ws=w.catalog.id;
        assert_eq!(w.purge(&app,&[a]).unwrap(),PurgeReport{count:1,residual:false});
        assert!(!note_path(&root,a).unwrap().exists());assert!(note_path(&root,b).unwrap().exists());
        assert_eq!(read_note(&root,b).unwrap(),body);
        assert_eq!(fs::read(asset_file(&root,&image).unwrap()).unwrap(),b"synthetic-long-path-image");
        assert_eq!(pending_recovery(&app,ws,a).unwrap(),None);
        assert_eq!(pending_recovery(&app,ws,b).unwrap().as_deref(),Some("draft"));
        let reopened=Workspace::open(root.clone(),Some(ws)).unwrap();
        assert!(!reopened.catalog.notes.contains_key(&a)&&reopened.catalog.notes.contains_key(&b));
        println!("NOTES PURGE LONG PATH: extended non-clobber move, atomic new/replace, attachment reuse, recovery purge and reopen passed");
    }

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
