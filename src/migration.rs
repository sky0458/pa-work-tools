//! Read-only discovery. Nothing is consumed or activated until a local preview
//! is accepted. Legacy encrypted vaults are opened only by a separate user action.
use crate::store::{self,Settings};
use anyhow::{Context as _,Result};
use rolan_core::model::{Database,Group,Id,Item,ItemKind,LinkState};
use serde_json::Value;
use std::path::{Path,PathBuf};
#[derive(Clone,Default)]
pub struct Sources{pub pa:Option<PathBuf>,pub rolan:Option<PathBuf>,pub mstsc:Option<PathBuf>,pub vault:Option<PathBuf>}
#[derive(Clone)]
pub enum Preview { Workbench(Settings),Controller(crate::floating::Options,bool) }
impl Sources {
    pub fn detect(root:&Path)->Self{
        let mut sources=Self::default();
        let existing=|p:PathBuf|p.is_file().then_some(p);
        if let Some(previous)=root.parent(){
            sources.pa=existing(previous.join("settings.json"));
            sources.vault=existing(previous.join("sessions.dat"));
        }
        if let Some(roaming)=std::env::var_os("APPDATA"){
            sources.rolan=existing(PathBuf::from(roaming).join("Rolan").join("data.json"));
        }
        if let Some(local)=std::env::var_os("LOCALAPPDATA"){
            let dir=PathBuf::from(local).join("mstsc-mgr");
            sources.mstsc=existing(dir.join("settings.json"));
            sources.vault=sources.vault.or_else(||existing(dir.join("vault.dpapi")));
        }
        sources
    }
}
pub fn preview(path:&Path,mstsc:bool)->Result<Preview>{
    let bytes=store::read(path)?;
    if mstsc{
        let data:Value=serde_json::from_slice(&bytes)?;
        let xy=|k:&str|data[k].as_i64().and_then(|i|i32::try_from(i).ok());
        let opts=crate::floating::Options{
            left_click:Default::default(),
            floating_opacity_percent:data["floating_opacity_percent"].as_u64().and_then(|n|u8::try_from(n).ok()).unwrap_or(50),
            global_hotkeys:data["global_hotkeys"].as_bool().unwrap_or(true),
            always_show_tabs:data["always_show_tabs"].as_bool().unwrap_or(false),
            position:xy("floating_ball_x").zip(xy("floating_ball_y")),
        };
        opts.validate()?;
        return Ok(Preview::Controller(opts,data["floating_controller"].as_bool().unwrap_or(true)));
    }
    let mut settings:Settings=serde_json::from_slice(&bytes)?;
    settings.library=Default::default();
    settings.keys.retain(|k,_|!k.starts_with("item:"));
    settings.validate()?;
    Ok(Preview::Workbench(settings))
}
pub fn launcher(path:&Path)->Result<Database>{
    let bytes=store::read(path)?;
    let source:crate::launcher::Library=if let Ok(legacy)=serde_json::from_slice::<Settings>(&bytes){legacy.library}else{serde_json::from_slice(&bytes)?};
    source.validate()?;
    let mut data=Database::default();
    data.settings.general.layout_locked=source.locked;
    data.settings.general.compact=source.compact;
    for (index,name) in source.groups.iter().enumerate(){
        let mut group=Group::new(name);
        group.id=Id::from_raw(format!("pa-v1-group-{index}"));
        for input in source.items.iter().filter(|i|&i.group==name){
            let path=Path::new(&input.target);
            let kind=if rolan_core::intake::is_url(&input.target){ItemKind::Url}
            else{rolan_core::intake::classify_path(&input.target,Some(path.is_dir()))};
            let mut item=Item::new(&input.name,kind,&input.target);
            // PA v1 has no creation date. Never invent one from the
            // import clock: the same file must produce an identical preview.
            item.created_at=0;
            item.id=Id::from_raw(&input.id);item.pinned=input.pinned;
            if kind.is_filesystem() && !path.is_file() && !path.is_dir(){item.link_state=LinkState::Broken;}
            group.items.push(item);
        }
        group.items.sort_by_key(|item|!item.pinned);
        data.groups.push(group);
    }
    data.selected_group=Some(data.groups.first().context("没有可迁入分组")?.id.clone());
    Ok(data)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]fn v1_repeatable_ids_and_disabled_floating(){
        let dir=tempfile::tempdir().unwrap();
        let p=dir.path().join("legacy.json");
        let mut s=Settings::default();s.floating=false;
        s.library.items.push(crate::launcher::Item{id:uuid::Uuid::new_v4().to_string(),name:"Sample".into(),target:"https://example.org/".into(),group:"常用".into(),..Default::default()});
        let bytes=serde_json::to_vec(&s).unwrap();std::fs::write(&p,&bytes).unwrap();
        let a=launcher(&p).unwrap();assert_eq!(a,launcher(&p).unwrap());
        assert_eq!(a.groups[0].items[0].created_at,0);
        let Preview::Workbench(s)=preview(&p,false).unwrap()else{panic!()};
        assert!(!s.floating && s.library.items.is_empty());
        assert_eq!(std::fs::read(&p).unwrap(),bytes);
    }
}
