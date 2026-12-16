//! One serial durable writer plus isolated catalog, file intake, icon and launch tasks.
//! A send wakes the UI executor; no heartbeat, unbounded icon queue or OS polling.
use std::{path::{Path,PathBuf},sync::mpsc, time::Duration};
use rolan_core::{model::{Database,Item,ItemKind,Id,TerminalKind,LinkState},persist::{DataPaths,Repository}};
use rolan_platform::{AppScanner,IconProvider,IconRequest,InstalledApp,Launcher,LaunchRequest,SystemActions,UserVerifier};
use rolan_platform_windows::{app_scan::WindowsAppScanner,launcher::WindowsLauncher,icon::WindowsIconProvider,system_action::WindowsSystemActions,biometrics::WindowsVerifier,file_track,util::expand_env};
use crate::app::{RolanApp,Screen};
use crate::editor::AppImportState;
use anyhow::{Result,ensure,Context as _};

#[derive(Clone)]
pub enum Pending {
    Open(Item),
    Command(String),
    Import(Database, bool, ImportStats),
    Remove(Vec<Id>),
    DeleteGroup(Id),
    External,
}
pub enum Reply {
    Done(Id,Result<Item>),
    Verify(usize,bool),
    VerifierAvailable(bool),
    Command(bool),
    Catalog(Vec<InstalledApp>,bool),
    Icon(String,Option<PathBuf>),
    CustomIcon(Id,Result<String>),
    Add(Id,Option<usize>,Vec<Item>,usize),
    Saved(Result<()>),
    SnapshotDue,
    History(Result<Vec<rolan_core::persist::Snapshot>>),
    Imported(Result<Database>,bool),
    Exported(bool),
    Reload(Result<Database>),
}

enum Write {
    Dirty,
    History,
    Save(Database,bool),
    Flush(async_channel::Sender<bool>),
    Reload,
}

pub struct Jobs {
    reply: mpsc::Sender<Reply>,
    rx: mpsc::Receiver<Reply>,
    scanner:std::sync::Arc<WindowsAppScanner>,
    icons:mpsc::SyncSender<(String,IconRequest)>,
    writer:mpsc::Sender<Write>,
    pub pending:Option<Pending>,
    pub dialog:bool,
    pub verifying:bool,
    pub choose_summon:bool,
    pub bound_summon:Option<String>,
    pub return_to_import:bool,
    pub busy:bool,
    // Single outstanding open/command. A later explicit recall revokes only
    // the automatic close, not the already authorized launch or its result.
    launch_owner:Option<usize>,
    pub intaking:bool,
    pub icon_pending:Option<Id>,
    pub enabled:bool,
    pub glass:bool,
    pub hold:bool,
    last_revision:u64,
    queued_revision:u64,
    pub snapshots:Option<Vec<rolan_core::persist::Snapshot>>,
}
fn post(tx:&mpsc::Sender<Reply>, result:Reply) {
    if tx.send(result).is_ok() { rolan_platform_windows::wake(); }
}
fn version(path:&Path) -> Result<Option<u64>> {
    use std::hash::{Hash,Hasher,DefaultHasher};
    if !path.try_exists()? { return Ok(None); }
    ensure!(path.metadata()?.len()<32*1024*1024,"启动台文件过大");
    let mut hash=DefaultHasher::new();
    std::fs::read(path)?.hash(&mut hash);
    Ok(Some(hash.finish()))
}
fn writer(rx:mpsc::Receiver<Write>,tx:mpsc::Sender<Reply>,paths:DataPaths,base:i64) {
    let repo=Repository::new(paths);
    let mut expected=version(&repo.paths.data_file);
    if repo.paths.data_file.is_file() {
        if let Ok(loaded)=read_database(&repo.paths.data_file) {
            if loaded.last_write_at != base { expected=Err(anyhow::anyhow!("外部版本已更改")); }
        }
    }
    let mut next=None;
    let mut durable=true;
    loop {
        let event=next.take().or_else(|| rx.recv().ok());
        match event {
            Some(Write::Dirty)=>{
                // Debounce a token, not a cloned database. The UI only takes a
                // snapshot when input has settled or a continuous drag hits 2s.
                let start=std::time::Instant::now();
                while start.elapsed()<Duration::from_secs(2){
                    match rx.recv_timeout(Duration::from_millis(220)){
                        Ok(Write::Dirty)=>{},
                        Ok(event)=>{next=Some(event);break;}
                        Err(_)=>break,
                    }
                }
                post(&tx,Reply::SnapshotDue);
            }
            Some(Write::History)=>{
                let result=rolan_core::persist::snapshot::list(&repo.paths.snapshots_dir);
                post(&tx,Reply::History(result.map_err(Into::into)));
            }
            Some(Write::Save(mut data,force))=>{
                let result=(||->Result<()>{
                    let actual=version(&repo.paths.data_file)?;
                    ensure!(force || expected.as_ref().ok()==Some(&actual),"检测到外部更新");
                    repo.save(&mut data)?;
                    expected=version(&repo.paths.data_file);
                    Ok(())
                })();
                durable=result.is_ok();
                post(&tx,Reply::Saved(result));
            }
            Some(Write::Reload)=>{
                let result=read_database(&repo.paths.data_file);
                if result.is_ok(){expected=version(&repo.paths.data_file);durable=true;}
                post(&tx,Reply::Reload(result));
            }
            Some(Write::Flush(done))=>{let _=done.try_send(durable);}
            None=>break,
        }
    }
}
fn read_database(path:&Path)->Result<Database> {
    ensure!(path.metadata()?.len()<=32*1024*1024,"文件过大");
    let mut data:Database=serde_json::from_slice(&std::fs::read(path)?)?;
    ensure!(data.schema_version<=rolan_core::model::SCHEMA_VERSION,"新版本备份，请升级后重试");
    data.migrate();
    let mut ids=std::collections::HashSet::new();
    for g in &data.groups {
        ensure!(ids.insert(g.id.clone()),"分组 ID 重复");
        for item in &g.items {ensure!(ids.insert(item.id.clone()),"项目 ID 重复");}
    }
    Ok(data)
}

impl Jobs {
    pub fn new(paths:DataPaths,base:i64)->Self{
        let (reply,rx)=mpsc::channel();
        let (icons,requests)=mpsc::sync_channel::<(String,IconRequest)>(256);
        let out=reply.clone();
        let dir=paths.icons_dir.clone();
        std::thread::spawn(move ||{
            let provider=WindowsIconProvider::new(dir,false);
            while let Ok((key,request))=requests.recv(){
                post(&out,Reply::Icon(key,provider.load_file(&request)));
            }
        });
        let (sender,saves)=mpsc::channel();
        let out=reply.clone();
        std::thread::spawn(move ||writer(saves,out,paths,base));
        Self{reply,rx,icons,scanner:Default::default(),writer:sender,pending:None,dialog:false,
             verifying:false,choose_summon:false,bound_summon:None,return_to_import:false,busy:false,launch_owner:None,intaking:false,icon_pending:None,enabled:false,glass:false,hold:false,last_revision:0,queued_revision:0,snapshots:None}
    }
    pub(crate) fn keep_panel_after_launch(&mut self) {
        self.launch_owner = None;
    }
    pub fn request_icon(&self,key:String,request:IconRequest)->bool {
        self.icons.try_send((key,request)).is_ok()
    }
    pub fn verifier_status(&self){
        let tx=self.reply.clone();
        std::thread::spawn(move||post(&tx,Reply::VerifierAvailable(WindowsVerifier.is_available())));
    }
    pub fn scan(&self,import:bool) {
        let (out,scanner)=(self.reply.clone(),self.scanner.clone());
        std::thread::spawn(move ||post(&out,Reply::Catalog(scanner.scan(),import)));
    }
    pub fn intake(&mut self,group:Id,at:Option<usize>,paths:&[PathBuf])->bool{
        if self.intaking || paths.is_empty(){return false;}
        self.intaking=true;
        let (out,scanner)=(self.reply.clone(),self.scanner.clone());
        let total=paths.len();
        let paths=paths[..total.min(128)].to_vec();
        std::thread::spawn(move ||{
            let items:Vec<_>=paths.into_iter().filter_map(|path| intake_file(&scanner,&path)).collect();
            let skipped=total-items.len();
            post(&out,Reply::Add(group,at,items,skipped));
        });
        true
    }
    // Only the worker acknowledges the durability barrier. A disconnected
    // worker drops the channel instead of manufacturing an acknowledgement.
    pub fn flush(&self)->async_channel::Receiver<bool> {
        let (tx,rx)=async_channel::bounded(1);
        let _=self.writer.send(Write::Flush(tx));
        rx
    }
}
fn shell_file(path:&Path)->bool{
    use std::path::{Component,Prefix};
    path.is_absolute() && path.as_os_str().to_str().is_some_and(|s|!s.chars().any(char::is_control))
        && matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(
            p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)|Prefix::UNC(_,_)|Prefix::VerbatimUNC(_,_)
        ))
}

fn intake_file(scanner:&WindowsAppScanner,path:&Path)->Option<Item>{
    if !shell_file(path){return None;}
    let raw=path.to_str()?;
    let mut item=if rolan_core::intake::is_shortcut(raw){
        // Read .lnk data through IShellLink, never resolve by invoking the
        // shortcut, invoke its target or honor the shortcut's run-as setting.
        let source=std::fs::metadata(path).ok()?;
        if !source.is_file() || source.len()>1024*1024 {return None;}
        let resolved=scanner.resolve_shortcut(raw)?;
        let target=Path::new(&resolved.target);
        if !shell_file(target){return None;}
        let mut item=resolved.to_item();
        let metadata=std::fs::metadata(target).ok();
        item.kind=rolan_core::intake::classify_path(&resolved.target,metadata.as_ref().map(std::fs::Metadata::is_dir));
        if metadata.is_none(){item.link_state=LinkState::Broken;}
        item
    }else{
        let target=expand_env(raw);
        let target_path=Path::new(&target);
        if !shell_file(target_path){return None;}
        let stat=std::fs::metadata(target_path).ok()?;
        rolan_core::intake::draft_from_path(raw,&target,Some(stat.is_dir()))?.into_item()
    };
    if item.kind.is_filesystem() && item.link_state!=LinkState::Broken{item.file_id=track(&item.target);}
    Some(item)
}

type IntakeKey=(ItemKind,String,Option<String>,Option<String>,Option<String>,Option<String>);
fn normalize_intake_path(path:&str)->String{
    let flat=path.replace('/',"\\").to_lowercase();
    if let Some(unc)=flat.strip_prefix(r"\\?\unc\"){return format!(r"\\{unc}");}
    flat.strip_prefix(r"\\?\").unwrap_or(&flat).trim_end_matches('\\').to_owned()
}
fn intake_key(item:&Item)->IntakeKey{
    let mut key=identity(item);
    if item.kind.is_filesystem(){
        key.1=normalize_intake_path(&item.target);
        key.3=key.3.map(|p|normalize_intake_path(&p));
        key.4=key.4.map(|p|normalize_intake_path(&p));
    }
    key
}
fn retain_intake_items(existing:&[Item],items:&mut Vec<Item>)->usize{
    use std::collections::HashSet;
    let mut seen:HashSet<_>=existing.iter().map(intake_key).collect();
    let n=items.len();
    items.retain(|item|seen.insert(intake_key(item)));
    n-items.len()
}

/// Normalize on a worker. Never join a path derived from an imported id,
/// copy an executable into the icon store or decode unbounded image data.
fn normalize_icon(path:&Path,dir:&Path)->Result<String>{
    use image::{ImageFormat,ImageReader};
    use std::io::{Cursor,Read};
    let ext=path.extension().and_then(|x|x.to_str()).unwrap_or_default().to_ascii_lowercase();
    ensure!(path.is_file(),"请选择本机图片或应用程序");
    let rgba=if ext=="exe"{
        let bitmap=WindowsIconProvider::shell_image(&path.to_string_lossy(),192).context("应用程序没有图标")?;
        image::RgbaImage::from_raw(bitmap.width,bitmap.height,bitmap.rgba).context("无效应用图标")?
    }else{
        let format=match ext.as_str(){
            "png"=>ImageFormat::Png,"jpg"|"jpeg"=>ImageFormat::Jpeg,"ico"=>ImageFormat::Ico,_=>anyhow::bail!("仅支持 PNG / JPG / ICO / EXE")
        };
        const MAX:u64=8*1024*1024;
        let mut bytes=Vec::new();
        std::fs::File::open(path)?.take(MAX+1).read_to_end(&mut bytes)?;
        ensure!(bytes.len()<=MAX as usize,"文件超过 8 MiB");
        let (w,h)=ImageReader::with_format(Cursor::new(&bytes),format).into_dimensions()?;
        ensure!(w>0 && h>0 && w<=4096 && h<=4096 && w*h<=4_194_304,"图片尺寸超过 4MP");
        image::load_from_memory_with_format(&bytes,format)?.thumbnail(256,256).to_rgba8()
    };
    std::fs::create_dir_all(dir)?;
    let file=format!("{}.png",Id::new());
    rgba.save_with_format(dir.join(&file),ImageFormat::Png)?;
    Ok(file)
}
fn track(path:&str) -> Option<rolan_core::model::FileTrack>{
    if path.starts_with(r"\\"){return None;}
    file_track::capture(Path::new(path))
}
fn launch(mut item:Item,terminal:TerminalKind)->Result<Item>{
    ensure!(!item.needs_review,"请先检查并保存导入项目");
    ensure!(!item.target.chars().any(char::is_control),"目标包含控制字符");
    if let Some(action)=item.system_action.filter(|_|item.kind==ItemKind::SystemAction) {
        let svc=WindowsSystemActions::new(rolan_platform_windows::capability::detect());
        ensure!(svc.is_supported(action),"当前系统不支持此操作");
        svc.perform(action)?;
        return Ok(item);
    }
    match item.kind {
        ItemKind::Url=>{
            let url=url::Url::parse(&item.target)?;
            ensure!(matches!(url.scheme(),"http"|"https") && url.host().is_some() && url.username().is_empty() && url.password().is_none(),"仅允许无内嵌凭据的 HTTP(S) 网址");
        }
        ItemKind::ShellUri=>ensure!(rolan_core::intake::is_shell_uri(&item.target),"不支持的系统位置"),
        ItemKind::UwpApp=>ensure!(item.target.contains('!')&&!item.target.contains(['\\','/','"',' ']),"无效应用 ID"),
        ItemKind::SystemAction=>anyhow::bail!("请选择系统操作"),
        _=>{
            let requested=expand_env(item.raw_target.as_deref().unwrap_or(&item.target));
            ensure!(Path::new(&requested).is_absolute(),"请选择绝对路径");
            let resolved=file_track::locate(item.file_id.as_ref(),&requested).context("无法定位，请右键重新定位")?;
            if let (Some(old),Some(now))=(item.file_id.as_ref(),track(&resolved.to_string_lossy())) {
                ensure!(*old==now,"原路径文件已替换，请重新定位");
            }
            item.target=resolved.to_string_lossy().into_owned();
            if item.file_id.is_none(){item.file_id=track(&item.target);}
        }
    }
    let launcher=WindowsLauncher::default();
    let request=LaunchRequest::from_item(&item,terminal,&|tool|launcher.tool_exists(tool));
    launcher.launch(&request)?;
    Ok(item)
}
impl RolanApp {
    pub fn restricted(&self)->bool{
        !self.jobs.enabled || self.session.is_locked() || (self.store.settings().general.lock_when_hidden && !self.session.is_visible())
    }
    pub fn save_if_changed(&mut self,force:bool){
        let revision=self.store.revision();
        if force{self.queue_snapshot(true);}
        else if !self.jobs.hold && revision!=self.jobs.last_revision {
            self.jobs.last_revision=revision;
            let _=self.jobs.writer.send(Write::Dirty);
        }
    }
    pub fn queue_snapshot(&mut self,force:bool){
        let revision=self.store.revision();
        if force || (!self.jobs.hold && revision!=self.jobs.queued_revision) {
            self.jobs.last_revision=revision;self.jobs.queued_revision=revision;
            let _=self.jobs.writer.send(Write::Save(self.store.database().clone(),force));
        }
    }
    pub fn read_history(&mut self){
        self.jobs.snapshots=None;
        let _=self.jobs.writer.send(Write::History);
    }
    fn begin_launch(&mut self) {
        self.jobs.busy = true;
        self.jobs.launch_owner = self.session.is_visible().then_some(self.summon_epoch);
    }
    pub fn request_open(&mut self,item:Item,confirmed:bool) {
        if self.restricted(){self.warn("请先解锁启动台");return;}
        if self.jobs.busy{return;}
        if item.needs_review{self.warn("导入项尚未授权，请先编辑并保存");return;}
        if item.is_broken() {self.warn("请右键重新定位此项目");return;}
        if !confirmed && (item.kind==ItemKind::Script || item.launch.run_as_admin || item.system_action.is_some_and(|a|a.is_destructive())) {
            self.jobs.pending=Some(Pending::Open(item));return;
        }
        let term=self.store.settings().search.terminal;
        self.begin_launch();
        let tx=self.jobs.reply.clone();
        std::thread::spawn(move||post(&tx,Reply::Done(item.id.clone(),launch(item,term))));
    }
    pub fn run_confirmed_command(&mut self,command:String){
        if self.restricted() || self.jobs.busy || !self.store.settings().general.command_mode || command.trim().is_empty() { return; }
        self.begin_launch();
        let tx=self.jobs.reply.clone();
        let term=self.store.settings().search.terminal;
        std::thread::spawn(move||{
            let launcher=WindowsLauncher::default();
            let request=LaunchRequest::Process{
                command:rolan_core::cmdline::terminal_command(term,&command,&|t|launcher.tool_exists(t)),working_directory:None};
            post(&tx,Reply::Command(launcher.launch(&request).is_ok()));
        });
    }
    pub fn authenticate(&mut self) {
        if self.jobs.verifying || !self.jobs.enabled {return;}
        self.jobs.verifying=true;
        let epoch=self.summon_epoch;
        let tx=self.jobs.reply.clone();
        std::thread::spawn(move||post(&tx,Reply::Verify(epoch,WindowsVerifier.verify("解锁 PA 启动台").should_unlock())));
    }
    pub fn import_file(&mut self,path:PathBuf,merge:bool){
        if self.restricted() || self.store.settings().general.layout_locked{return;}
        let tx=self.jobs.reply.clone();
        std::thread::spawn(move||post(&tx,Reply::Imported(read_database(&path),merge)));
    }
    pub fn apply_custom_icon(&mut self,source:&Path){
        if self.restricted() || self.store.settings().general.layout_locked{return;}
        let Some(dir)=self.store.paths().map(|p|p.icons_dir.clone())else{self.warn("无图标目录");return;};
        let token=Id::new();
        self.jobs.icon_pending=Some(token.clone());
        let path=source.to_path_buf();
        let tx=self.jobs.reply.clone();
        std::thread::spawn(move||{
            let result=normalize_icon(&path,&dir);
            post(&tx,Reply::CustomIcon(token,result));
        });
    }
    pub fn export_file(&self,path:PathBuf) {
        if self.restricted(){return;}
        let tx=self.jobs.reply.clone();
        let mut data=self.store.database().clone();
        data.settings.general.elevated_autostart=false;
        data.settings.general.launch_at_login=false;
        std::thread::spawn(move||{
            let result=serde_json::to_vec_pretty(&data).ok().is_some_and(|b|rolan_core::persist::atomic::write_atomic(&path,&b,None).is_ok());
            post(&tx,Reply::Exported(result));
        });
    }
    pub fn finish_work(&mut self)->bool {
        let mut changed=false;
        while let Ok(reply)=self.jobs.rx.try_recv(){
            changed=true;
            match reply {
                Reply::SnapshotDue=>self.queue_snapshot(false),
                Reply::History(Ok(list))=>self.jobs.snapshots=Some(list),
                Reply::History(Err(_))=>{self.jobs.snapshots=Some(vec![]);self.warn("无法列出快照，请检查数据目录");}
                Reply::Saved(Ok(()))=>{},
                Reply::Saved(Err(_))=>{self.jobs.hold=true;self.jobs.pending=Some(Pending::External);}
                Reply::VerifierAvailable(available)=>self.services.capabilities.supports_user_verification=available,
                Reply::Verify(epoch,ok)=>{
                    self.jobs.verifying=false;
                    if epoch==self.summon_epoch && self.session.is_visible() && self.jobs.enabled {
                        if ok {self.session.unlock()}else{self.warn("验证不可用或已取消，仍保持锁定");}
                    }
                }
                Reply::Catalog(apps,import)=>{
                    self.set_installed_apps(apps.clone());
                    if import && !self.restricted(){self.jobs.return_to_import=matches!(self.screen,Screen::Onboarding(_));self.filter_field=None;self.app_import=Some(AppImportState::new(apps));self.screen=Screen::AppImport;}
                }
                Reply::CustomIcon(token,result)=>{
                    if self.jobs.icon_pending.as_ref()!=Some(&token){continue;}
                    self.jobs.icon_pending=None;
                    if self.screen!=Screen::ItemEditor || self.restricted(){continue;}
                    if let Some(ed)=self.item_editor.as_mut(){
                        match result{
                            Ok(file)=>{ed.custom_icon=Some(file);ed.error=None;}
                            Err(err)=>ed.error=Some(format!("图标未更改：{err}"))
                        }
                    }
                }
                Reply::Icon(key,path)=>{
                    if let Some(slot)=self.icon_file_memo.get_mut(&key) {
                        if *slot != path {
                            *slot=path;
                            self.grid_icon_revision=self.grid_icon_revision.wrapping_add(1);
                        }
                    }
                }
                Reply::Add(group,at,mut items,unsupported)=>{
                    self.jobs.intaking=false;
                    if self.restricted() || self.store.settings().general.layout_locked{
                        self.warn("拖入未保存：启动台已锁定或关闭");
                        continue;
                    }
                    let Some(target)=self.store.database().groups.iter().find(|g|g.id==group) else{
                        self.warn("拖入未保存：原分组已移除");
                        continue;
                    };
                    let duplicates=retain_intake_items(&target.items,&mut items);
                    let broken=items.iter().filter(|i|i.link_state==LinkState::Broken).count();
                    let n=self.store.insert_batch(&group,at,items);
                    let message=format!("已添加 {n} 项 · 重复 {duplicates} · 不支持/超限 {unsupported} · 断链 {broken}");
                    self.info(message);
                }
                Reply::Done(id,result)=>{
                    self.jobs.busy=false;
                    let owner=self.jobs.launch_owner.take();
                    match result {
                        Ok(item)=>{
                            let id=item.id.clone();
                            self.store.update_item(&id,|i|{
                                i.target=item.target;i.file_id=item.file_id;i.link_state=LinkState::Ok;
                            });
                            self.store.record_launch(&id);
                            self.finish_launch_visibility(owner);
                        },
                        Err(e)=>{
                            if e.to_string().starts_with("无法定位")||e.to_string().starts_with("原路径文件已替换"){self.store.set_link_state(&id,LinkState::Broken);}
                            self.warn(format!("未启动：{e}"))
                        },
                    }
                }
                Reply::Command(ok)=>{
                    self.jobs.busy=false;
                    let owner=self.jobs.launch_owner.take();
                    if ok {self.finish_launch_visibility(owner);}
                    else{self.warn("命令未启动，请核查终端和系统策略");}
                }
                Reply::Exported(ok)=>if ok {self.info("已导出")} else {self.warn("导出失败，请检查写入权限")},
                Reply::Imported(data,merge)=>match data{
                    Ok(d) if !self.restricted()=>self.preview_import(d,merge),
                    _=>self.warn("无法预览此备份，请检查来源和格式"),
                },
                Reply::Reload(Ok(db))=>{self.store.replace_database(db);self.jobs.last_revision=self.store.revision();self.jobs.queued_revision=self.jobs.last_revision;self.jobs.hold=false;self.register_hotkeys();}
                Reply::Reload(Err(_))=>{self.jobs.pending=Some(Pending::External);self.warn("重新加载失败，已保留本机更改");}
            }
        }
        changed
    }
    pub fn decide(&mut self,accept:bool) {
        if self.restricted(){return;}
        let Some(command)=self.jobs.pending.take() else{return};
        if let Pending::External=command {
            if accept {self.jobs.hold=false;self.save_if_changed(true);}
            else {let _=self.jobs.writer.send(Write::Reload);}
            return;
        }
        if !accept{return;}
        match command {
            Pending::Command(text)=>self.run_confirmed_command(text),
            Pending::Open(item)=>self.request_open(item,true),
            Pending::Remove(ids)=>{
                // Recheck at confirmation, since the shared Workbench can
                // lock the layout while this panel is showing the gate.
                if self.store.settings().general.layout_locked {
                    self.warn("解除布局锁后才能从启动台移除项目");
                    return;
                }
                let removed=self.store.remove_items(&ids);
                self.session.clear_selection();
                if removed>0 {
                    if self.session.mode()==rolan_core::session::PanelMode::Search{self.refresh_search();}
                    self.register_hotkeys();
                    self.info(format!("已移除 {removed} 项 · 源文件未删除"));
                }
            }
            Pending::DeleteGroup(id)=>{self.store.remove_group(&id);self.register_hotkeys();}
            Pending::Import(data,merge,_)=>self.apply_import(data,merge),
            Pending::External=>{}
        }
    }
}

pub fn identity(item:&Item)->(ItemKind,String,Option<String>,Option<String>,Option<String>,Option<String>) {
    let path=if item.kind==ItemKind::Url {item.target.clone()} else if item.kind==ItemKind::SystemAction {
        format!("{:?}",item.system_action)
    } else {item.target.to_lowercase()};
    (item.kind,path,item.launch.arguments.clone(),item.launch.working_directory.clone(),item.launch.open_with_path.clone(),item.launch.browser_path.clone())
}

#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub struct ImportStats{
    pub total:usize,pub duplicate_ids:usize,pub duplicate_targets:usize,pub missing:usize,pub unverified:usize,
}
/// Compute once at the transition into confirmation, not on every frame.
/// Do not ask the filesystem to follow untrusted paths or remote shares.
fn import_stats(current:&Database,incoming:&Database)->ImportStats{
    use std::collections::HashSet;
    let ids:HashSet<_>=current.groups.iter().map(|g|&g.id).chain(current.all_items().map(|i|&i.id)).collect();
    let mut targets:HashSet<_>=current.all_items().map(identity).collect();
    let foreign=incoming.platform!=rolan_core::model::Platform::current();
    let mut stats=ImportStats::default();
    for item in incoming.all_items(){
        stats.total+=1;
        if ids.contains(&item.id){stats.duplicate_ids+=1;}
        else if !targets.insert(identity(item)){stats.duplicate_targets+=1;}
        if item.is_broken() || (foreign&&item.kind!=ItemKind::Url){stats.missing+=1;}
        else if item.kind.is_filesystem(){stats.unverified+=1;}
    }
    stats
}

/// Imports are data, not a grant of authority. Keep local privacy, network and
/// startup choices, discard machine identities and require review before execution.
pub fn merge_data(current:&Database,mut incoming:Database, merge:bool)->Database {
    use rolan_core::model::Platform;
    let foreign=incoming.platform!=Platform::current();
    let mut next=current.clone();
    if !merge {
        next.groups.clear();
        next.settings.appearance=incoming.settings.appearance;
        next.settings.appearance.opacity=next.settings.appearance.clamped_opacity();
    }
    let mut ids=std::collections::HashSet::new();
    for g in &next.groups {ids.insert(g.id.clone());ids.extend(g.items.iter().map(|i|i.id.clone()));}
    let mut targets:std::collections::HashSet<_>=next.all_items().map(identity).collect();
    for mut group in incoming.groups.drain(..) {
        let existing=next.group_index(&group.id).or_else(||next.groups.iter().position(|g|g.name==group.name));
        if existing.is_none() && !ids.insert(group.id.clone()){continue;}
        group.items.retain_mut(|item|{
            if !ids.insert(item.id.clone()) || (merge && !targets.insert(identity(item))) {return false;}
            item.needs_review |= item.kind!=ItemKind::Url || !item.launch.is_default() || item.raw_target.is_some();
            item.launch.run_as_admin=false;
            item.file_id=None;
            item.shortcut_icon=None;
            item.hotkey=None;
            item.custom_icon=None;
            if foreign {
                item.launch=Default::default();
                if item.kind!=ItemKind::Url {item.link_state=LinkState::Broken;}
            }
            true
        });
        if let Some(index)=existing {next.groups[index].items.append(&mut group.items);}
        else {next.groups.push(group);}
    }
    next.migrate();
    next
}
impl RolanApp {
    pub fn preview_import(&mut self,data:Database,merge:bool){
        if self.restricted()||self.jobs.pending.is_some(){return;}
        if self.store.settings().general.layout_locked{self.warn("请先解除布局锁定");return;}
        let stats=import_stats(self.store.database(),&data);
        self.jobs.pending=Some(Pending::Import(data,merge,stats));
    }
    fn apply_import(&mut self,data:Database,merge:bool){
        if self.restricted() || self.store.settings().general.layout_locked{return;}
        let next=merge_data(self.store.database(),data,merge);
        self.store.replace_database(next);
        self.register_hotkeys(); self.refresh_theme(); self.session.clear_selection();
        self.save_if_changed(false);
        self.info("已写入启动台；脚本和本地目标需先编辑确认，快捷键需重新绑定");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn path_intake_dedupes_case_slashes_and_batch_without_merging_argument_variants(){
        let a=Item::new("A",ItemKind::App,r"C:\Desk\App.exe");
        let same=Item::new("Renamed",ItemKind::App,"c:/desk/app.EXE");
        let mut with_args=same.clone();
        with_args.launch.arguments=Some("--Mode A".into());
        let another=Item::new("B",ItemKind::App,r"\\?\C:\Desk\B.exe");
        let b=Item::new("B Alias",ItemKind::App,r"c:\DESK\b.exe");
        let mut incoming=vec![same,with_args.clone(),another.clone(),b];
        assert_eq!(retain_intake_items(&[a],&mut incoming),2);
        assert_eq!(incoming,vec![with_args,another]);
    }
    #[test]
    fn migration_preserves_distinct_commands_and_local_security() {
        let mut old=Database::first_run();
        let mut a=Item::new("A",ItemKind::App,r"C:\Tools\Demo.exe");
        a.launch.arguments=Some("--first".into());a.launch.run_as_admin=true;
        let mut b=a.clone();b.id=Id::new();b.launch.arguments=Some("--second".into());
        old.groups[0].items.extend([a,b]);old.settings.general.fetch_favicons=true;
        let once=merge_data(&Database::first_run(),old.clone(),true);
        let twice=merge_data(&once,old,true);
        assert_eq!(once,twice);assert_eq!(twice.total_items(),2);
        let mut extra=once.clone();
        extra.groups[0].items[1].id=Id::new();
        assert_eq!(import_stats(&once,&extra),ImportStats{total:2,duplicate_ids:1,duplicate_targets:1,unverified:2,missing:0});
        assert!(!twice.settings.general.fetch_favicons);
        assert!(twice.all_items().all(|i|i.needs_review && !i.launch.run_as_admin));
    }
}
