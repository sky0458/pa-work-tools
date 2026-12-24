//! Shared Notes paper/chrome interaction palette. Paper choice remains metadata.
use super::{prefs::OPACITY_MIN, workspace::Paper};
use gpui::{rgb,Hsla};

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Palette{
    pub paper:u32,pub header:u32,pub ink:u32,pub hover:u32,pub selected:u32,
    pub focus:u32,pub selection:u32,pub placeholder:u32,pub edge:u32,
}
impl Palette{
    pub fn new(paper:Paper,high:bool)->Self{
        if high{return Self{paper:0xffffff,header:0xffffff,ink:0x000000,
            hover:0xe6e6e6,selected:0xd0d0d0,focus:0x000000,selection:0x9ed3ff,
            placeholder:0xe6e6e6,edge:0x000000};}
        let (paper,header,hover,selected,placeholder,edge)=match paper{
            Paper::Yellow=>(0xfff6cf,0xf2dea0,0xe7ce84,0xdcc074,0xeee6cc,0xbba66b),
            Paper::Blue=>(0xeaf4ff,0xc8deef,0xb8d1e4,0xa6c4dc,0xdceaf4,0x8caec6),
            Paper::Green=>(0xf0f8d7,0xd9e9b9,0xc8dc9e,0xb8ce87,0xe3edce,0x9bad79),
            Paper::Rose=>(0xffedf0,0xf0cdd5,0xe8b8c5,0xdca5b5,0xf3dfe3,0xbd94a2),
            Paper::Plain=>(0xf8f7f4,0xe2ddd2,0xd6cfc2,0xc7bfb0,0xe9e5df,0xa9a396),
        };
        Self{paper,header,ink:0x282519,hover,selected,focus:0x675321,
            selection:0xabc9ee,placeholder,edge}
    }
    pub fn chrome(high:bool)->Self{Self::new(Paper::default(),high)}
    pub fn surface(color:u32,opacity:u8,translucent:bool)->Hsla{
        rgb(color).opacity(if translucent{f32::from(opacity.clamp(OPACITY_MIN,100))/100.}else{1.}).into()
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn shared_default_palette_preserves_paper_choices_and_contrast(){
        let default=Palette::chrome(false);
        assert_eq!(default,Palette::new(Paper::Yellow,false));
        assert_eq!((default.paper,default.header,default.ink),(0xfff6cf,0xf2dea0,0x282519));
        assert_ne!(default.header,Palette::new(Paper::Blue,false).header);
        assert_eq!(Palette::chrome(true),Palette::new(Paper::Rose,true));
        assert_eq!(Palette::surface(default.header,75,false).a,1.);
        assert_eq!(Palette::surface(default.header,75,true).a,0.75);
    }
}
