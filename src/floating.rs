//! MSTSC owns this controller. No launcher or global appearance setting writes here.
use serde::{Serialize,Deserialize};
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(default,deny_unknown_fields)]
pub struct Options {
    pub global_hotkeys:bool,
    pub always_show_tabs:bool,
    pub floating_opacity_percent:u8,
    pub position:Option<(i32,i32)>,
}
impl Default for Options {
    fn default()->Self { Self {global_hotkeys:true,always_show_tabs:false,floating_opacity_percent:50,position:None} }
}
impl Options {
    pub fn validate(&self)->anyhow::Result<()>{
        let n=self.floating_opacity_percent;
        anyhow::ensure!((10..=100).contains(&n) && n%5==0,"浮窗不透明度须为 10% 到 100%，每步 5%");
        Ok(())
    }
}
