//! The same wrapped lines drive painting, caret, mouse hits, and the TSF text extent.
use gpui::{fill, point, px, size, App, Bounds, ContentMask, Corners, FontStyle, FontWeight, Hsla,
    Pixels, Point, StrikethroughStyle, TextAlign, TextRun, Window, WrappedLine};
use std::{collections::HashMap, ops::Range, rc::Rc};
use super::{assets::Picture, document::{self, ImageRef, Projection, TaskRef, Style}, workspace::{ImageSize, Meta}};

const ROW: f32 = 21.;
const INSET: f32 = 9.;

pub struct Layout {
    pub rows: Vec<Row>,
    pub height: Pixels,
    pub width: Pixels,
    pub revision: u64,
    ink: Hsla,
    high: bool,
    shapes: HashMap<LineKey,Rc<WrappedLine>>,
}
#[derive(Clone,PartialEq,Eq,Hash)]
struct LineKey { text: String, styles: Vec<(usize,Style)> }
pub struct Row {
    pub range: Range<usize>,
    pub top: Pixels,
    pub height: Pixels,
    pub part: Part,
    boxes:Vec<Checkbox>,
    code_block:bool,
}
struct Checkbox{
    task:TaskRef,
    bounds:Bounds<Pixels>,
    graphical:bool,
}
pub enum Part {
    Text { shaped: Option<Rc<WrappedLine>>, line_height: Pixels },
    Image { image: ImageRef, title: Option<WrappedLine>, mode: ImageSize, aspect: Option<f32> },
}

#[derive(Clone)]
pub struct Painted {
    pub layout: Rc<Layout>,
    pub area: Bounds<Pixels>,
    pub scroll: Pixels,
}

impl Layout {
    pub fn build(p: &Projection, rev: u64, width: Pixels, meta: &Meta, ink: Hsla, high: bool,
        mut dimensions: impl FnMut(&str) -> Option<f32>, old: Option<&Self>, win: &Window) -> Self {
        let available = (width - px(INSET*2.)).max(px(1.));
        let mut out = Layout { rows: Vec::new(), height: px(INSET), width, revision: rev, ink, high, shapes: HashMap::new() };
        let reuse = old.filter(|p| p.ink==ink && p.high==high && p.width==width).map(|p| &p.shapes);
        let mut cursor = 0;
        for (image,range) in p.images() {
            // Each image occupies one scannable row. Surrounding text still has exact adjacent caret stops.
            if cursor < range.start { out.text(p,cursor..range.start,available,reuse,win); }
            let mode = meta.image_sizes.get(&image.key).copied().unwrap_or_default();
            let aspect = dimensions(&image.target);
            let image_width = if mode==ImageSize::Compact { available.min(px(166.)) } else { available };
            let height = if mode==ImageSize::Title { px(29.) } else {
                aspect.map_or(px(56.),|a| (image_width / a.max(0.01)).clamp(px(25.),px(232.))) + px(8.)
            };
            let label = if image.alt.trim().is_empty() { "图片".to_owned() } else { image.alt.clone() };
            let label = format!("▧ {}", label.replace(['\n','\r']," "));
            let done=p.pieces.get(p.pieces.partition_point(|piece|piece.view.end<=range.start))
                .is_some_and(|piece|piece.style&document::DONE!=0);
            let run = TextRun { len:label.len(),font:win.text_style().font(),color:ink,background_color:None,underline:None,
                strikethrough:done.then_some(StrikethroughStyle{thickness:px(1.),color:Some(ink)}) };
            let title = win.text_system().shape_text(label.into(),px(13.),&[run],Some(available),Some(1))
                .ok().and_then(|lines|lines.into_iter().next());
            out.rows.push(Row {range:range.clone(),top:out.height,height,
                part:Part::Image{image:image.clone(),title,mode,aspect},boxes:Vec::new(),code_block:false});
            out.height += height;
            cursor = range.end;
        }
        if cursor < p.text.len() || cursor == 0 || p.text.ends_with('\n') {
            out.text(p,cursor..p.text.len(),available,reuse,win);
        }
        out.height += px(INSET);
        out
    }

    fn text(&mut self, p: &Projection, range: Range<usize>, width: Pixels, reuse: Option<&HashMap<LineKey,Rc<WrappedLine>>>, win: &Window) {
        let mut at=range.start;
        for text in p.text[range].split('\n') {
            let mut start=at;
            let end=at+text.len();
            loop {
                // Bound a single shaper job even when pasting an extremely long unbroken line.
                let stop = document::char_boundary(&p.text,(start+6144).min(end));
                self.one_text(p,start..stop,width,reuse,win);
                if stop>=end { break; }
                start=stop;
            }
            at=end+1;
        }
    }

    fn one_text(&mut self,p:&Projection,range:Range<usize>,width:Pixels,
        reuse:Option<&HashMap<LineKey,Rc<WrappedLine>>>,win:&Window){
        let mut styles=Vec::new();
        let mut text=p.text[range.clone()].replace('\r'," ");
        let mut heading=false;
        let i=p.pieces.partition_point(|piece|piece.view.end<=range.start);
        let code_block=if range.is_empty(){p.pieces.get(i).is_some_and(|p|p.style&document::BLOCK_CODE!=0&&p.view.contains(&range.start))}
            else{p.pieces[i..].iter().take_while(|piece|piece.view.start<range.end).any(|p|p.style&document::BLOCK_CODE!=0)};
        for piece in p.pieces[i..].iter().take_while(|piece|piece.view.start<range.end) {
            let lo=piece.view.start.max(range.start);
            let hi=piece.view.end.min(range.end);
            if lo>=hi { continue; }
            let kind=piece.style;
            // Both task states use exactly the same invisible glyph for
            // shaping. They retain their three-byte source/view mapping;
            // only the vector tick below changes. Never compensate by x.
            if kind&document::BOX!=0 && &text[lo-range.start..hi-range.start]=="☑"{
                text.replace_range(lo-range.start..hi-range.start,"☐");
            }
            heading|=kind & document::HEADING != 0;
            styles.push((hi-lo,kind));
        }
        let font_size=if heading {17.} else {14.};
        let line_height=px(if heading {26.} else {ROW});
        let key=LineKey {text,styles};
        let shaped=if key.text.is_empty(){None}else{
            self.shapes.get(&key).or_else(||reuse.and_then(|cache|cache.get(&key))).cloned()
                .or_else(||{
                    let mut runs=Vec::with_capacity(key.styles.len());
                    for &(len,kind) in &key.styles{
                        let mut font=win.text_style().font();
                        if kind & document::BOLD != 0 {font.weight=FontWeight::BOLD;}
                        if kind & document::ITALIC != 0 {font.style=FontStyle::Italic;}
                        if kind & (document::TABLE|document::CODE|document::TASK_PREFIX) != 0 {font.family="Consolas".into();}
                        let color=if kind&document::BOX!=0{gpui::rgba(0x00000000).into()}
                            else if kind & document::LINK != 0 && !self.high{gpui::rgb(0x185c92).into()}else{self.ink};
                        let strike=if kind&(document::STRIKE|document::DONE)!=0 && kind&document::BOX==0{
                            Some(StrikethroughStyle{thickness:px(1.),color:Some(self.ink)})
                        }else{None};
                        runs.push(TextRun {len,font,color,background_color:None,underline:None,strikethrough:strike});
                    }
                    win.text_system().shape_text(key.text.clone().into(),px(font_size),&runs,Some(width),None)
                        .ok().and_then(|lines|lines.into_iter().next().map(Rc::new))
                })
        };
        if let Some(line)=&shaped{self.shapes.insert(key,line.clone());}
        let height=shaped.as_ref().map_or(line_height,|line|line.size(line_height).height);
        let mut boxes=Vec::new();
        if let Some(line)=shaped.as_ref(){
            let first=p.tasks.partition_point(|task|task.view.end<=range.start);
            for task in p.tasks[first..].iter().take_while(|task|task.view.start<range.end){
                if task.view.start<range.start||task.view.end>range.end{continue;}
                let Some(a)=line.position_for_index(task.view.start-range.start,line_height)else{continue;};
                let Some(b)=line.position_for_index(task.view.end-range.start,line_height)else{continue;};
                let width=if a.y==b.y{(b.x-a.x).abs().max(px(1.))}else{px(14.)};
                // Reserve the marker's actual measured advance; paint a
                // larger outline centered in that advance and its natural
                // neighboring whitespace. No simulated character padding.
                let (w,h)=if task.graphical{(px(17.),px(17.))}
                    else{(width,line_height-px(2.))};
                let rect=Bounds::new(point(px(INSET)+a.x+(width-w)/2.,self.height+a.y+(line_height-h)/2.),size(w,h));
                boxes.push(Checkbox{task:task.task.clone(),bounds:rect,graphical:task.graphical});
            }
        }
        self.rows.push(Row{range,top:self.height,height,part:Part::Text{shaped,line_height},boxes,code_block});
        self.height+=height;
    }

    fn at_view(&self, index: usize) -> Option<&Row> {
        let i = self.rows.partition_point(|row| row.range.end < index);
        let row = self.rows.get(i).or_else(||self.rows.last())?;
        // At an image's left boundary, the preceding text row is a better caret stop.
        Some(row)
    }
    /// The caret after an image sits near its top-right, so caret-only
    /// scrolling can leave almost the entire new thumbnail below the clip.
    /// Reveal the row itself, or pin its top if it is taller than the viewport.
    pub fn reveal_attachment(&self,end:usize,scroll:Pixels,viewport:Pixels)->Option<Pixels>{
        let row=self.at_view(end)?;
        if row.range.end!=end || !matches!(&row.part,Part::Image{..}){return None;}
        Some(reveal_row(row.top,row.height,scroll,viewport))
    }

    pub fn pos(&self,index:usize)->Option<(Point<Pixels>,Pixels)>{
        let row=self.at_view(index)?;
        let local=index.clamp(row.range.start,row.range.end)-row.range.start;
        match &row.part{
            Part::Text{shaped,line_height}=>{
                let point=shaped.as_ref().and_then(|l|l.position_for_index(local,*line_height)).unwrap_or(point(px(0.),px(0.)));
                Some((gpui::point(px(INSET)+point.x,row.top+point.y),*line_height))
            }
            Part::Image{..}=>Some((point(if local==0{px(INSET)}else{(self.width-px(INSET)).max(px(INSET))},row.top+px(3.)),px(21.))),
        }
    }
}

impl Painted {
    fn screen_box(&self,bounds:Bounds<Pixels>)->Bounds<Pixels>{
        Bounds::new(point(self.area.left()+bounds.left(),self.area.top()+bounds.top()-self.scroll),bounds.size)
    }
    pub fn checkbox_at(&self,p:Point<Pixels>)->Option<TaskRef>{
        if p.x<self.area.left()||p.x>=self.area.right()||p.y<self.area.top()||p.y>=self.area.bottom(){return None;}
        let y=p.y-self.area.top()+self.scroll;
        let row=self.layout.rows.get(self.layout.rows.partition_point(|r|r.top+r.height<=y))?;
        row.boxes.iter().find(|check|{
            let b=self.screen_box(check.bounds);
            p.x>=b.left()&&p.x<b.right()&&p.y>=b.top()&&p.y<b.bottom()
        }).map(|check|check.task.clone())
    }
    pub fn fixture_code_row(&self)->Option<Bounds<Pixels>>{
        let i=self.layout.rows.partition_point(|r|r.top+r.height<=self.scroll);
        self.layout.rows[i..].iter().take_while(|r|r.top<self.scroll+self.area.size.height)
            .find_map(|row|{
                let rect=Bounds::new(point(self.area.left()+px(INSET),self.area.top()+row.top-self.scroll),
                    size((self.area.size.width-px(INSET*2.)).max(px(1.)),row.height));
                (row.code_block&&rect.top()>=self.area.top()&&rect.bottom()<=self.area.bottom()).then_some(rect)
            })
    }

    pub fn fixture_geometry(&self,projection:&Projection)->Vec<(Bounds<Pixels>,Option<(Point<Pixels>,Pixels)>)>{
        let i=self.layout.rows.partition_point(|r|r.top+r.height<=self.scroll);
        self.layout.rows[i..].iter().take_while(|r|r.top<self.scroll+self.area.size.height)
            .flat_map(|r|r.boxes.iter()).filter_map(|check|{
                let r=self.screen_box(check.bounds);
                if r.left()<self.area.left()||r.right()>self.area.right()||r.top()<self.area.top()||r.bottom()>self.area.bottom(){return None;}
                let body=self.layout.pos(projection.view_at(check.task.body.start)).map(|(p,h)|
                    (point(self.area.left()+p.x,self.area.top()+p.y-self.scroll),h));
                Some((r,body))
            }).take(4).collect()
    }

    pub fn hit(&self,p:Point<Pixels>)->Option<(usize,Option<ImageRef>)>{
        let x=p.x-self.area.origin.x-px(INSET);
        let y=p.y-self.area.origin.y+self.scroll;
        let i=self.layout.rows.partition_point(|r|r.top+r.height<=y);
        let row=self.layout.rows.get(i).or_else(||self.layout.rows.last())?;
        if i>=self.layout.rows.len(){return Some((row.range.end,None));}
        match &row.part{
            Part::Image{image,..}=>{
                let visual=if x>self.area.size.width/2. {row.range.end} else {row.range.start};
                Some((visual,Some(image.clone())))
            }
            Part::Text{shaped,line_height}=>{
                let offset=shaped.as_ref().map_or(0,|l|
                    l.closest_index_for_position(point(x,(y-row.top).max(px(0.))),*line_height)
                        .unwrap_or_else(|v|v));
                Some((row.range.start+offset.min(row.range.len()),None))
            }
        }
    }
    pub fn bounds(&self,range:Range<usize>)->Option<Bounds<Pixels>>{
        let (a,h)=self.layout.pos(range.start)?;
        let (b,_)=self.layout.pos(range.end)?;
        let w=if (a.y-b.y).abs()>px(0.5){px(1.)}else{(a.x-b.x).abs().max(px(1.))};
        Some(Bounds::new(point(self.area.left()+a.x,self.area.top()+a.y-self.scroll),size(w,h)))
    }

    pub fn visible_images(&self)->impl Iterator<Item=&ImageRef> {
        let i=self.layout.rows.partition_point(|row|row.top+row.height<=self.scroll);
        self.layout.rows[i..].iter().take_while(|row|row.top<self.scroll+self.area.size.height)
            .filter_map(|row|match &row.part {
                Part::Image{image,mode,..} if *mode!=ImageSize::Title=>Some(image),
                _=>None,
            })
    }

    pub fn object_bounds(&self, id: &Range<usize>) -> Option<Bounds<Pixels>> {
        let row=self.layout.rows.iter().find(|r|matches!(&r.part,Part::Image{image,..} if &image.source==id))?;
        let area=Bounds::new(point(self.area.left()+px(INSET),self.area.top()+row.top-self.scroll),
            size((self.area.size.width-px(2.*INSET)).max(px(1.)),row.height));
        (area.bottom()>self.area.top() && area.top()<self.area.bottom()).then_some(area)
    }

    pub fn draw(&self,selected:Range<usize>,marked:Option<Range<usize>>,caret:Option<usize>,
        theme:(Hsla,Hsla,Hsla,Hsla),mut image_for:impl FnMut(&str)->Option<Picture>,win:&mut Window,cx:&mut App){
        let (selection,accent,placeholder,code_background)=theme;
        let clip=self.area.intersect(&win.content_mask().bounds);
        let first=self.layout.rows.partition_point(|row|row.top+row.height<=self.scroll);
        win.with_content_mask(Some(ContentMask{bounds:clip}),|win|{
            for row in self.layout.rows[first..].iter().take_while(|row|row.top<self.scroll+self.area.size.height){
                let y=self.area.top()+row.top-self.scroll;
                let x=self.area.left()+px(INSET);
                let max_w=(self.area.size.width-px(INSET*2.)).max(px(1.));
                let selected_row=selected.start<row.range.end && row.range.start<selected.end;
                match &row.part{
                    Part::Text{shaped,line_height}=>{
                        if row.code_block{
                            // One plain quad per visual block row, no parser,
                            // syntax colours, runtime or GPU resource per language.
                            win.paint_quad(fill(Bounds::new(point(x,y),size(max_w,row.height)),
                                code_background));
                        }
                        if selected_row{
                            let a=selected.start.max(row.range.start)-row.range.start;
                            let b=selected.end.min(row.range.end)-row.range.start;
                            span(win,shaped.as_deref(),a..b,point(x,y),max_w,*line_height,selection,false);
                        }
                        if let Some(line)=shaped{let _=line.paint(point(x,y),*line_height,TextAlign::Left,None,win,cx);}
                        for check in &row.boxes{
                            if check.graphical{paint_checkbox(win,self.screen_box(check.bounds),check.task.checked,accent);}
                        }
                        if let Some(marked)=marked.as_ref().filter(|mark|mark.start<row.range.end && row.range.start<mark.end){
                            let a=marked.start.max(row.range.start)-row.range.start;
                            let b=marked.end.min(row.range.end)-row.range.start;
                            span(win,shaped.as_deref(),a..b,point(x,y),max_w,*line_height,accent,true);
                        }
                    }
                    Part::Image{image,title,mode,aspect}=>{
                        let w=if *mode==ImageSize::Compact{max_w.min(px(166.))}else{max_w};
                        let outer=Bounds::new(point(x,y+px(2.)),size(w,row.height-px(4.)));
                        win.paint_quad(fill(outer,if selected_row{selection}else{placeholder}));
                        if let Some(pic)=(*mode!=ImageSize::Title).then(||image_for(&image.target)).flatten(){
                            let aspect=aspect.unwrap_or(pic.width as f32 / pic.height.max(1) as f32);
                            let h=(outer.size.width / aspect.max(0.01)).min((outer.size.height-px(4.)).max(px(1.)));
                            let w=(h*aspect).min(outer.size.width);
                            let inside=Bounds::new(point(outer.left()+(outer.size.width-w)/2.,outer.top()+px(2.)),size(w,h));
                            let _=win.paint_image(inside,inside,Corners::default(),pic.draw,0,false);
                        }else if let Some(title)=title{
                            let _=title.paint(point(x+px(7.),y+px(3.)),px(21.),TextAlign::Left,Some(outer),win,cx);
                        }
                    }
                }
            }
            if let Some(caret)=caret.and_then(|c|self.bounds(c..c)){
                win.paint_quad(fill(Bounds::new(caret.origin,size(px(1.5),caret.size.height)),accent));
            }
        });
    }
}

fn paint_checkbox(win:&mut Window,b:Bounds<Pixels>,checked:bool,ink:Hsla){
    let l=b.left();let t=b.top();
    let mut stroke=gpui::PathBuilder::stroke(px(1.35));
    stroke.move_to(point(l+px(1.),t+px(1.)));
    stroke.line_to(point(b.right()-px(1.),t+px(1.)));
    stroke.line_to(point(b.right()-px(1.),b.bottom()-px(1.)));
    stroke.line_to(point(l+px(1.),b.bottom()-px(1.)));
    stroke.line_to(point(l+px(1.),t+px(1.)));
    if checked{
        stroke.move_to(point(l+px(3.6),t+px(8.)));
        stroke.line_to(point(l+px(7.0),t+px(11.4)));
        stroke.line_to(point(l+px(13.5),t+px(4.5)));
    }
    if let Ok(path)=stroke.build(){win.paint_path(path,ink);}
}

fn reveal_row(top:Pixels,height:Pixels,scroll:Pixels,viewport:Pixels)->Pixels{
    let bottom=top+height.min(viewport);
    if top<scroll{top}
    else if bottom>scroll+viewport{bottom-viewport}
    else{scroll}
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn attachment_at_end_reveals_pixels_rather_than_just_its_caret(){
        assert_eq!(reveal_row(px(300.),px(170.),px(100.),px(225.)),px(245.));
        assert_eq!(reveal_row(px(300.),px(360.),px(100.),px(225.)),px(300.));
        assert_eq!(reveal_row(px(300.),px(170.),px(275.),px(225.)),px(275.));
        assert_eq!(reveal_row(px(220.),px(180.),px(270.),px(225.)),px(220.));
    }
}

fn span(win:&mut Window,line:Option<&WrappedLine>,range:Range<usize>,origin:Point<Pixels>,
    width:Pixels,height:Pixels,color:Hsla,underline:bool){
    let Some(line)=line else{return;};
    let Some(a)=line.position_for_index(range.start,height)else{return;};
    let Some(b)=line.position_for_index(range.end,height)else{return;};
    let first=(a.y/height).round() as i32;
    let last=(b.y/height).round() as i32;
    for row in first..=last{
        let x1=if row==first{a.x}else{px(0.)};
        let x2=if row==last{b.x}else{width};
        let y=origin.y+height * (row as f32)+if underline{height-px(1.)}else{px(1.)};
        let extent=if underline{px(1.)}else{height-px(2.)};
        win.paint_quad(fill(Bounds::new(point(origin.x+x1.min(x2),y),size((x2-x1).abs().max(px(1.)),extent)),color));
    }
}
