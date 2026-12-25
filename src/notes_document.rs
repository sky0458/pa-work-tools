//! One UTF-8 backing document. Rendered characters and image objects carry source ranges.
use std::{collections::BTreeMap, ops::Range};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use unicode_segmentation::UnicodeSegmentation;
use super::workspace::MAX_TEXT;

pub type Style = u16;
pub const BOLD: Style = 1;
pub const ITALIC: Style = 2;
pub const CODE: Style = 4;
pub const LINK: Style = 8;
pub const QUOTE: Style = 16;
pub const TABLE: Style = 32;
pub const STRIKE: Style = 64;
pub const HEADING: Style = 128;
pub const DONE: Style = 256;
pub const BOX: Style = 512;
pub const TASK_PREFIX: Style = 1024;
pub const BLOCK_CODE: Style = 2048;

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct TaskRef {
    pub marker: Range<usize>,
    pub body: Range<usize>,
    pub checked: bool,
}

#[derive(Clone,Debug)]
pub struct ProjectedTask {
    pub task: TaskRef,
    pub view: Range<usize>,
    pub graphical: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageRef {
    pub source: Range<usize>,
    pub target: String,
    pub alt: String,
    pub key: String,
}

#[derive(Debug)]
pub struct Piece {
    pub source: Range<usize>,
    pub view: Range<usize>,
    pub style: Style,
    pub image: Option<ImageRef>,
    linear: bool,
}

#[derive(Debug, Default)]
pub struct Projection {
    pub text: String,
    pub pieces: Vec<Piece>,
    pub tasks: Vec<ProjectedTask>,
}
#[derive(Clone, Debug)]
struct Substitution {
    source: Range<usize>,
    text: String,
    image: Option<ImageRef>,
    task: bool,
    prefix_task: Option<Range<usize>>,
}

fn overlaps(a: &Range<usize>, b: &Range<usize>) -> bool { a.start < b.end && b.start < a.end }

fn trim_markers(subs: &mut Vec<Substitution>, range: &Range<usize>, n: usize) {
    if range.len() >= n * 2 {
        substitute(subs, range.start..range.start + n, "");
        substitute(subs, range.end - n..range.end, "");
    }
}

fn substitute(subs: &mut Vec<Substitution>, source: Range<usize>, text: &str) {
    if !source.is_empty() {
        subs.push(Substitution { source, text: text.into(), image: None, task:false,prefix_task:None });
    }
}

fn tag_style(tag: &Tag<'_>) -> Style {
    match tag {
        Tag::Heading { .. } => HEADING | BOLD,
        Tag::Emphasis => ITALIC,
        Tag::Strong => BOLD,
        Tag::Strikethrough => STRIKE,
        Tag::CodeBlock(_) => CODE | BLOCK_CODE,
        Tag::BlockQuote(_) => QUOTE,
        Tag::Table(_) => TABLE,
        Tag::TableHead => BOLD,
        Tag::Link { .. } => LINK,
        _ => 0,
    }
}

fn add_style(marks: &mut Vec<(usize, Style, bool)>, range: &Range<usize>, style: Style) {
    if style != 0 && !range.is_empty() {
        marks.push((range.start, style, true));
        marks.push((range.end, style, false));
    }
}

#[derive(Clone, Default)]
pub struct Parsed {
    subs: Vec<Substitution>,
    styles: Vec<(usize, Style, bool)>,
    spans: Vec<(Range<usize>,Style)>,
    multiline: Vec<Range<usize>>,
    protected: Vec<Range<usize>>,
    quotes: Vec<Range<usize>>,
    items: Vec<(usize, Option<u64>)>,
    tasks: Vec<TaskRef>,
}

#[derive(Clone, Debug)]
pub struct Delta {
    pub old: Range<usize>,
    pub inserted: usize,
}

impl Delta {
    fn move_range(&self, range:&Range<usize>)->Option<Range<usize>>{
        if range.end <= self.old.start { return Some(range.clone()); }
        if range.start >= self.old.end {
            let shift = |n: usize| n - self.old.len() + self.inserted;
            return Some(shift(range.start)..shift(range.end));
        }
        None
    }
}

fn task_at(source:&str,start:usize,subs:&mut Vec<Substitution>,tasks:&mut Vec<TaskRef>){
    let Some(marker)=source.get(start..start+3) else{return;};
    let checked=match marker{"[ ]"=>false,"[x]"|"[X]"=>true,_=>return};
    if tasks.last().is_some_and(|task|task.marker.start==start){return;}
    let end=start+3;
    let line=&source[end..source[end..].find('\n').map_or(source.len(),|n|end+n)];
    let body_end=end+line.trim_end_matches('\r').len();
    let body=(end+super::editing::spaces(line)).min(body_end)..body_end;
    tasks.push(TaskRef{marker:start..end,body,checked});
    subs.push(Substitution{source:start..end,text:if checked{"☑".into()}else{"☐".into()},image:None,task:true,prefix_task:None});
}

impl Parsed {
    pub fn parse(source: &str) -> Self {
        let mut subs = Vec::new();
        let mut spans=Vec::new();
        let mut images = BTreeMap::<String, usize>::new();
        let mut multiline=Vec::new();
        let (mut protected,mut quotes,mut items)=(Vec::new(),Vec::new(),Vec::new());
        let mut list=Vec::<(Option<u64>,usize)>::new();
        let mut prefixes=Vec::<(Range<usize>,usize,Option<u64>,char)>::new();
        let mut tasks=Vec::new();
        let mut image: Option<(ImageRef, usize)> = None;
        let parser_options = Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH;
        for (event, range) in Parser::new_ext(source, parser_options).into_offset_iter() {
            if let Some((open, depth)) = image.as_mut() {
                match event {
                    Event::Start(Tag::Image { .. }) => { *depth += 1; }
                    Event::End(TagEnd::Image) => {
                        *depth -= 1;
                        if *depth == 0 {
                            let (open, _) = image.take().expect("open image");
                            subs.push(Substitution { source: open.source.clone(), text: "\u{fffc}".into(), image: Some(open),task:false,prefix_task:None });
                        }
                    }
                    Event::Text(text) | Event::Code(text) => {
                        // Alt text is display-only. Preserve the backing label unaltered.
                        for grapheme in text.graphemes(true).take(120) {
                            if open.alt.len() + grapheme.len() > 480 { break; }
                            open.alt.push_str(grapheme);
                        }
                    }
                    _ => {}
                }
                continue;
            }
            let Some(raw_text) = source.get(range.clone()) else { continue; };
            match event {
                Event::Start(Tag::Image { dest_url, .. }) => {
                    let target = dest_url.into_string();
                    let ordinal = images.entry(target.clone()).or_default();
                    *ordinal += 1;
                    let key = if target.len() <= 140 { format!("{target}#{ordinal}") } else { String::new() };
                    image = Some((ImageRef { source: range, target, alt: String::new(), key }, 1));
                }
                Event::Start(tag) => {
                    if matches!(&tag,Tag::Table(_)|Tag::CodeBlock(_)|Tag::Link{..}) &&
                        raw_text.trim_end_matches(['\r','\n']).contains('\n') {
                        multiline.push(range.start..range.start+raw_text.trim_end_matches(['\r','\n']).len());
                    }
                    let style=tag_style(&tag);
                    if style!=0{spans.push((range.clone(),style));}
                    match tag {
                        Tag::Strong | Tag::Strikethrough => trim_markers(&mut subs, &range, 2),
                        Tag::Emphasis => trim_markers(&mut subs, &range, 1),
                        Tag::Heading { .. } => {
                            let n = raw_text.bytes().take_while(|&b| b == b'#').count();
                            if n > 0 {
                                let ws = raw_text.as_bytes()[n..].iter().take_while(|&&b| b == b' ' || b == b'\t').count();
                                substitute(&mut subs, range.start..range.start + n + ws, "");
                            }
                        }
                        Tag::BlockQuote(_) => {
                            quotes.push(range.clone());
                            if raw_text.starts_with('>'){substitute(&mut subs,range.start..range.start+1,"│");}
                        }
                        Tag::List(first) => list.push((first,range.start)),
                        Tag::Item => {
                            let ordinal=list.last_mut().and_then(|counter|{
                                let n=counter.0?;
                                counter.0=Some(n.saturating_add(1));
                                Some(n)
                            });
                            let offset=super::editing::spaces(raw_text);
                            if let Some((kind,len))=super::editing::marker(&raw_text[offset..]){
                                let at=range.start+offset;
                                items.push((at,ordinal));
                                if let Some((_,group))=list.last(){
                                    let separator=match kind{super::editing::Marker::Bullet(_)=>'•',super::editing::Marker::Ordered(sep)=>sep};
                                    prefixes.push((at..at+len,*group,ordinal,separator));
                                }
                                // Some CommonMark parsers do not emit a task
                                // token until the item has content. Accept an
                                // explicitly empty marker in a real list item,
                                // but not an indented code block or prose.
                                let rest=&raw_text[offset+len..];
                                let padding=super::editing::spaces(rest);
                                if (1..=4).contains(&padding)&&rest.as_bytes()[..padding].iter().all(|&b|b==b' '){
                                    let first=rest[padding..].split('\n').next().unwrap_or("");
                                    if ["[ ]","[x]","[X]"].into_iter().any(|m|first.strip_prefix(m)
                                        .is_some_and(|body|body.trim_matches([' ','\t','\r']).is_empty())){
                                        task_at(source,at+len+padding,&mut subs,&mut tasks);
                                    }
                                }
                                match kind{
                                    super::editing::Marker::Bullet(_)=>substitute(&mut subs,at..at+len,"•"),
                                    super::editing::Marker::Ordered(sep) if ordinal.is_some()=>{
                                        let label=format!("{}{sep}",ordinal.unwrap());
                                        if raw_text[offset..offset+len]!=label{substitute(&mut subs,at..at+len,&label);}
                                    }
                                    _=>{}
                                }
                            }
                        }
                        Tag::HtmlBlock | Tag::CodeBlock(pulldown_cmark::CodeBlockKind::Indented) =>
                            protected.push(range.clone()),
                        Tag::Link { .. } if raw_text.starts_with('[') => {
                            // The parser established this link's enclosing range. Search backwards from the
                            // destination syntax, ignoring escaped brackets; images inside a label win priority.
                            let end_label = raw_text.char_indices().find_map(|(offset, c)| {
                                if c != ']' || !matches!(raw_text[offset + 1..].as_bytes().first(), Some(b'(' | b'[')) { return None; }
                                let escapes = raw_text[..offset].bytes().rev().take_while(|&b| b == b'\\').count();
                                (escapes % 2 == 0).then_some(offset)
                            }).or_else(|| raw_text.ends_with(']').then_some(raw_text.len().saturating_sub(1)));
                            if let Some(end) = end_label.filter(|&end| end > 0) {
                                substitute(&mut subs, range.start..range.start + 1, "");
                                substitute(&mut subs, range.start + end..range.end, "");
                            }
                        }
                        Tag::CodeBlock(pulldown_cmark::CodeBlockKind::Fenced(_)) => {
                            protected.push(range.clone());
                            if let Some(first_end) = raw_text.find('\n') {
                                substitute(&mut subs, range.start..range.start + first_end, "");
                                let trimmed = raw_text.trim_end_matches(['\r', '\n']);
                                if let Some(last_start) = trimmed.rfind('\n').map(|i| i + 1) {
                                    let fence = trimmed[last_start..].trim();
                                    if last_start > first_end && fence.len() >= 3 &&
                                        (fence.bytes().all(|x| x == b'~') || fence.bytes().all(|x| x == b'\x60')) {
                                        substitute(&mut subs, range.start + last_start..range.start + trimmed.len(), "");
                                    }
                                }
                            }
                        }
                        Tag::Table(_) => {
                            // Pipe columns are visible separators in this single-pane editor. The parsed
                            // alignment line is a visual rule. Its original bytes remain in the document.
                            let mut offset = range.start;
                            for (idx, line) in raw_text.split_inclusive('\n').enumerate() {
                                if idx == 1 && line.chars().all(|c| matches!(c,'|' | '-' | ':' | ' ' | '\r' | '\n' | '\t')) {
                                    let n = line.trim_end_matches(['\r','\n']).len();
                                    if n > 0 {
                                        subs.push(Substitution { source: offset..offset + n, text: "─".repeat(n.min(80)), image: None,task:false,prefix_task:None });
                                    }
                                } else {
                                    for (j, c) in line.char_indices() {
                                        if c == '|' && !line[..j].ends_with('\\') {
                                            substitute(&mut subs, offset + j..offset + j + 1, "│");
                                        }
                                    }
                                }
                                offset += line.len();
                            }
                        }
                        _ => {}
                    }
                }
                Event::End(TagEnd::List(_)) => {list.pop();}
                Event::Code(_) => {
                    spans.push((range.clone(),CODE));
                    let n = raw_text.bytes().take_while(|&b| b == b'\x60').count();
                    if n > 0 { trim_markers(&mut subs, &range, n); }
                }
                Event::TaskListMarker(_) =>
                    task_at(source,range.start,&mut subs,&mut tasks),
                Event::Text(text) if text.as_ref() != raw_text && !raw_text.contains('\n') => {
                    // Escape/entity rewrites are indivisible projection pieces, not guesses at byte offsets.
                    substitute(&mut subs, range, text.as_ref());
                }
                _ => {}
            }
        }
        // Task-list prefixes are part of the rendered checkbox column, not
        // an independently changing "active line" decoration. The parser
        // established every list item; associate a task with only its own
        // preceding marker. Preserve original bytes and explicit raw mode.
        prefixes.sort_unstable_by_key(|(r,_,_,_)|r.start);
        let mut columns=BTreeMap::<usize,usize>::new();
        let mut leaders=Vec::new();
        for task in &tasks{
            let i=prefixes.partition_point(|(r,_,_,_)|r.start<task.marker.start);
            let Some((prefix,group,ordinal,separator))=i.checked_sub(1).and_then(|i|prefixes.get(i))else{continue;};
            if prefix.end>task.marker.start || !source[prefix.end..task.marker.start].bytes().all(|b|matches!(b,b' '|b'\t')){continue;}
            let label=ordinal.map_or_else(||separator.to_string(),|n|format!("{n}{separator}"));
            let width=columns.entry(*group).or_default();*width=(*width).max(label.chars().count());
            leaders.push((prefix.clone(),*group,label,task.marker.clone()));
        }
        let mut replacements=BTreeMap::new();
        for (prefix,group,label,marker) in leaders{
            let pad=columns[&group].saturating_sub(label.chars().count());
            let text=format!("{}{}"," ".repeat(pad),label);
            replacements.insert(prefix.start,Substitution{source:prefix,text,image:None,task:false,prefix_task:Some(marker)});
        }
        subs.retain(|s|!replacements.get(&s.source.start).is_some_and(|r|r.source==s.source));
        subs.extend(replacements.into_values());
        // Resolve overlapping Markdown rewrites once per parse. An image
        // always wins over markup internal to its own label or wrapper.
        let mut image_ranges:Vec<_>=subs.iter().filter_map(|s|s.image.as_ref().map(|i|i.source.clone())).collect();
        image_ranges.sort_unstable_by_key(|r|r.start);
        subs.retain(|item| {
            source.is_char_boundary(item.source.start) && source.is_char_boundary(item.source.end) &&
            (item.image.is_some() || !image_ranges.get(image_ranges.partition_point(|image|image.end<=item.source.start))
                .is_some_and(|image|overlaps(image,&item.source)))
        });
        subs.sort_by_key(|item|(item.source.start,usize::MAX-item.source.end));
        multiline.sort_unstable_by_key(|r|(r.start,usize::MAX-r.end));
        items.sort_unstable_by_key(|(at,_)|*at);
        tasks.sort_unstable_by_key(|task|task.marker.start);
        let mut out=Self{subs,styles:Vec::new(),spans,multiline,protected,quotes,items,tasks};
        out.rebuild_styles();
        out
    }

    pub fn task_marker(&self,marker:&Range<usize>)->Option<&TaskRef>{
        let i=self.tasks.binary_search_by_key(&marker.start,|task|task.marker.start).ok()?;
        (self.tasks[i].marker==*marker).then(||&self.tasks[i])
    }

    pub fn ordinal_at(&self, at:usize)->Option<Option<u64>>{
        self.items.binary_search_by_key(&at,|(start,_)|*start).ok().map(|i|self.items[i].1)
    }

    pub fn protected_at(&self, at:usize)->bool{
        self.protected.iter().any(|span|span.contains(&at))
    }

    pub fn quoted_at(&self, at:usize)->bool{
        self.quotes.iter().any(|span|span.contains(&at))
    }

    pub fn unit(&self, source:&str, caret:usize)->Range<usize>{
        let at=char_boundary(source,caret);
        // At the right edge after typing the closing marker, stay in that
        // edit island. Movement to the next source line ends the island.
        if let Some(range)=self.multiline.iter().find(|r|r.start<=at && at<=r.end){return range.clone();}
        let start=source[..at].rfind('\n').map_or(0,|left|left+1);
        let end=source[at..].find('\n').map_or(source.len(),|right|at+right);
        start..end
    }

    pub fn image_edited_at(&self, at:usize, change:&Delta)->Option<Range<usize>>{
        let made=change.old.start..change.old.start+change.inserted;
        self.subs.iter().filter_map(|s|s.image.as_ref()).find(|image|
            image.source.start<=at && at<=image.source.end && overlaps(&image.source,&made)
        ).map(|image|image.source.clone())
    }

    /// Use the last agreed syntax while an IME or a larger background parse
    /// is in flight. Only untouched substitutions survive; never project
    /// provisional composition as markup. New syntax is published by version.
    pub fn remap(&mut self, delta:&Delta){
        self.tasks.retain_mut(|task|{
            let (Some(marker),Some(body))=(delta.move_range(&task.marker),delta.move_range(&task.body))else{return false;};
            task.marker=marker;task.body=body;true
        });
        self.subs.retain_mut(|item|{
            let Some(next)=delta.move_range(&item.source)else{return false;};
            if item.task && self.tasks.binary_search_by_key(&next.start,|task|task.marker.start).is_err(){return false;}
            if let Some(marker)=item.prefix_task.as_mut(){
                let Some(mapped)=delta.move_range(marker)else{return false;};
                if self.tasks.binary_search_by_key(&mapped.start,|t|t.marker.start).is_err(){return false;}
                *marker=mapped;
            }
            item.source=next.clone();
            if let Some(img)=item.image.as_mut(){img.source=next;}
            true
        });
        self.multiline.retain_mut(|r|{
            if let Some(next)=delta.move_range(r){*r=next;true}else{false}
        });
        self.spans.retain_mut(|(r,_)|{
            if let Some(next)=delta.move_range(r){*r=next;true}else{false}
        });
        self.rebuild_styles();
    }

    fn rebuild_styles(&mut self){
        self.styles.clear();
        for (range,style) in &self.spans{add_style(&mut self.styles,range,*style);}
        for task in &self.tasks{if task.checked{add_style(&mut self.styles,&task.body,DONE);}}
        self.styles.sort_unstable_by_key(|(at,_,starts)|(*at,*starts));
    }

    pub fn project(&self,source:&str,raw:bool,active:Option<&Range<usize>>,literal_image:Option<&Range<usize>>)->Projection{
        let mut out=Projection::default();
        let literal_all=0..source.len();
        let active=if raw{Some(&literal_all)}else{active};
        let mut input=0;
        let mut style_pos=0;
        let mut mask=[0u32;12];
        let end_item=Substitution{source:source.len()..source.len(),text:String::new(),image:None,task:false,prefix_task:None};
        for item in self.subs.iter().filter(|item|{
            if raw{return false;}
            if item.task||item.prefix_task.is_some(){return true;}
            if let Some(image)=&item.image{
                !literal_image.is_some_and(|range|overlaps(range,&image.source))
            }else{
                !active.is_some_and(|range|overlaps(range,&item.source)) &&
                    !literal_image.is_some_and(|range|overlaps(range,&item.source))
            }
        }).chain(std::iter::once(&end_item)){
            if item.source.start<input || item.source.end>source.len(){continue;}
            while input<item.source.start{
                let style=consume_style(&self.styles,&mut style_pos,&mut mask,input);
                let mut end=self.styles.get(style_pos).map_or(item.source.start,|(at,_,_)|(*at).min(item.source.start));
                let mut literal=false;
                for range in [active,literal_image].into_iter().flatten(){
                    if range.start<=input && input<range.end{literal=true;end=end.min(range.end);}
                    else if input<range.start{end=end.min(range.start);}
                }
                if let Some(text)=source.get(input..end){out.push(input..end,text,if literal{style&(DONE|BLOCK_CODE|if style&BLOCK_CODE!=0{CODE}else{0})}else{style},None,true);}
                input=end;
            }
            let style=consume_style(&self.styles,&mut style_pos,&mut mask,input);
            if !item.text.is_empty(){
                let linear=item.prefix_task.is_some()&&source.get(item.source.clone())==Some(item.text.as_str());
                out.push(item.source.clone(),&item.text,if item.task{BOX}else if item.prefix_task.is_some(){TASK_PREFIX}else{style},item.image.clone(),linear);
            }
            input=item.source.end;
        }
        for task in &self.tasks{
            let view=out.view_range(task.marker.clone());
            if !view.is_empty(){out.tasks.push(ProjectedTask{task:task.clone(),view,graphical:!raw});}
        }
        out
    }
}

impl Projection {
    #[cfg(test)]
    pub fn from_source(source:&str,raw:bool,literal:Option<&Range<usize>>)->Self{
        Parsed::parse(source).project(source,raw,literal,literal)
    }
    fn push(&mut self, source: Range<usize>, text: &str, style: Style, image: Option<ImageRef>, linear: bool) {
        if !linear || !text.as_bytes().contains(&b'\t') {
            return self.push_piece(source,text,style,image,linear);
        }
        // One visual grapheme for one source tab. Unlike four UTF-8 spaces,
        // this never creates extra mouse, arrow, IME or deletion stops.
        let mut from=0;
        for (at,_) in text.match_indices('\t'){
            self.push_piece(source.start+from..source.start+at,&text[from..at],style,None,true);
            self.push_piece(source.start+at..source.start+at+1,"\u{2003}",style,None,false);
            from=at+1;
        }
        self.push_piece(source.start+from..source.end,&text[from..],style,None,true);
    }

    fn push_piece(&mut self,source:Range<usize>,text:&str,style:Style,image:Option<ImageRef>,linear:bool){
        if text.is_empty() { return; }
        let start = self.text.len();
        self.text.push_str(text);
        self.pieces.push(Piece { source, view: start..self.text.len(), style, image, linear });
    }

    pub fn images(&self) -> impl Iterator<Item = (&ImageRef, &Range<usize>)> {
        self.pieces.iter().filter_map(|piece| Some((piece.image.as_ref()?, &piece.view)))
    }

    pub fn view_at(&self, source: usize) -> usize {
        let i = self.pieces.partition_point(|piece| piece.source.end < source);
        let Some(piece) = self.pieces.get(i) else { return self.text.len(); };
        if source <= piece.source.start { return piece.view.start; }
        if source >= piece.source.end || !piece.linear { return piece.view.end; }
        piece.view.start + source - piece.source.start
    }

    pub fn source_at(&self, visual: usize, prefer_after: bool) -> usize {
        let at = visual.min(self.text.len());
        let i = self.pieces.partition_point(|piece| piece.view.end < at || prefer_after && piece.view.end == at);
        let Some(piece) = self.pieces.get(i) else { return self.pieces.last().map_or(0, |piece| piece.source.end); };
        if at <= piece.view.start { piece.source.start }
        else if at >= piece.view.end { piece.source.end }
        else if piece.linear { piece.source.start + at - piece.view.start }
        else if prefer_after { piece.source.end } else { piece.source.start }
    }

    pub fn source_range(&self, visual: Range<usize>) -> Range<usize> {
        let start = self.source_at(visual.start, true);
        if visual.is_empty() { return start..start; }
        let end = self.source_at(visual.end, false).max(start);
        start..end
    }

    pub fn view_range(&self, source: Range<usize>) -> Range<usize> {
        self.view_at(source.start)..self.view_at(source.end)
    }
}

fn consume_style(events: &[(usize, Style, bool)], index: &mut usize, counts: &mut [u32; 12], offset: usize) -> Style {
    while let Some(&(at, style, starts)) = events.get(*index).filter(|(at, _, _)| *at <= offset) {
        let _ = at;
        for (i, count) in counts.iter_mut().enumerate() {
            if style & (1 << i) != 0 {
                *count = if starts { count.saturating_add(1) } else { count.saturating_sub(1) };
            }
        }
        *index += 1;
    }
    counts.iter().enumerate().fold(0, |mask, (i, &count)| if count > 0 { mask | (1 << i) } else { mask })
}

#[derive(Clone)]
struct Edit {
    start: usize,
    old: String,
    new: String,
    before: Range<usize>,
    reversed: bool,
    after: Range<usize>,
    after_reversed: bool,
}

struct Composition {
    range: Range<usize>,
    original: String,
    before: Range<usize>,
    reversed: bool,
}

pub struct Document {
    text: String,
    pub selection: Range<usize>,
    anchor: usize,
    pub revision: u64,
    pub content_epoch: u64,
    pub last_delta: Option<Delta>,
    pub raw: bool,
    pub literal: Option<Range<usize>>,
    composition: Option<Composition>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
}

impl Document {
    pub fn new(text: String) -> Self {
        Self { text, selection: 0..0, anchor: 0, revision: 0, content_epoch:0,last_delta:None,raw: false, literal: None,
            composition: None, undo: Vec::new(), redo: Vec::new() }
    }
    pub fn text(&self) -> &str { &self.text }
    pub fn composing(&self) -> bool { self.composition.is_some() }
    pub fn marked(&self) -> Option<Range<usize>> { self.composition.as_ref().map(|mark| mark.range.clone()) }
    pub fn cursor(&self) -> usize { if self.reversed() { self.selection.start } else { self.selection.end } }
    pub fn reversed(&self) -> bool { !self.selection.is_empty() && self.anchor == self.selection.end }
    #[cfg(test)]
    pub fn project(&self) -> Projection { Projection::from_source(&self.text, self.raw, self.literal.as_ref()) }

    pub fn select(&mut self, range: Range<usize>, reversed: bool) {
        let start = char_boundary(&self.text, range.start);
        let end = char_boundary(&self.text, range.end.max(start));
        self.selection = start..end;
        self.anchor = if reversed { end } else { start };
    }

    pub fn move_to(&mut self, at: usize, extend: bool) {
        let at = char_boundary(&self.text, at);
        if extend { self.select(self.anchor.min(at)..self.anchor.max(at), at < self.anchor); }
        else { self.select(at..at, false); }
        if self.literal.as_ref().is_some_and(|active| at < active.start || at > active.end) && !self.composing() {
            self.literal = None;
        }
    }
    pub fn open_literal(&mut self, source: Range<usize>) {
        self.literal = Some(source.clone());
        self.move_to(source.start, false);
    }

    fn insert(&mut self, r: Range<usize>, value: &str) -> bool {
        if self.text.get(r.clone()).is_none() || self.text.len() - r.len() + value.len() > MAX_TEXT {
            return false;
        }
        if let Some(span) = self.literal.as_mut() {
            if r.start >= span.start && r.end <= span.end {
                span.end = span.end - r.len() + value.len();
            } else {
                self.literal = None;
            }
        }
        self.last_delta=Some(Delta{old:r.clone(),inserted:value.len()});
        self.content_epoch=self.content_epoch.wrapping_add(1);
        self.text.replace_range(r, value);
        true
    }

    pub fn replace(&mut self, range: Range<usize>, replacement: &str) -> bool {
        if self.composing() { return self.finish_composition(Some(replacement)); }
        let Some(old) = self.text.get(range.clone()) else { return false; };
        let mut edit = Edit { start: range.start, old: old.to_owned(), new: replacement.to_owned(),
            before: self.selection.clone(), reversed: self.reversed(), after: 0..0,after_reversed:false };
        if edit.old == edit.new {
            let at = range.start + replacement.len();
            self.select(at..at, false);
            return false;
        }
        if !self.insert(range, replacement) { return false; }
        let at = edit.start + replacement.len();
        self.select(at..at, false);
        edit.after = self.selection.clone();
        self.remember(edit);
        true
    }

    /// Toggle only the checked byte. The previous caret and even a
    /// reversed selection survive both the click and its undo/redo.
    pub fn toggle_task(&mut self, task:&TaskRef)->bool{
        if self.composing(){return false;}
        let Some(marker)=self.text.get(task.marker.clone())else{return false;};
        let old=match marker{"[ ]" if !task.checked=>" ","[x]" if task.checked=>"x","[X]" if task.checked=>"X",_=>return false};
        let next=if task.checked{" "}else{"x"};
        let start=task.marker.start+1;
        let before=self.selection.clone();
        let reversed=self.reversed();
        let edit=Edit{start,old:old.to_owned(),new:next.to_owned(),before:before.clone(),reversed,
            after:before.clone(),after_reversed:reversed};
        if !self.insert(start..start+1,next){return false;}
        self.select(before,reversed);
        self.remember(edit);
        true
    }

    /// One edit transaction over the touched logical rows. The half-open
    /// selection does not affect a following row when it ends at its start.
    /// Caret/selection retain their logical text position and orientation.
    pub fn indent_lines(&mut self,width:u8,tabs:bool,reverse:bool)->bool{
        if self.composing()||!(1..=8).contains(&width){return false;}
        let before=self.selection.clone();
        let reversed=self.reversed();
        let bytes=self.text.as_bytes();
        let start=bytes[..before.start].iter().rposition(|&b|b==b'\n').map_or(0,|i|i+1);
        let touched=if before.is_empty(){before.end}else{before.end-1};
        let end=bytes[touched..].iter().position(|&b|b==b'\n').map_or(bytes.len(),|i|touched+i);
        let unit=if tabs{"\t".to_owned()}else{" ".repeat(width as usize)};
        // Prefix operations remain in the original byte coordinate space.
        let mut ops=Vec::<(usize,usize,usize)>::new();
        let mut at=start;
        loop{
            let remove=if reverse{
                if bytes.get(at)==Some(&b'\t'){1}else{
                    bytes[at..].iter().take(width as usize).take_while(|&&b|b==b' ').count()
                }
            }else{0};
            let add=if reverse{0}else{unit.len()};
            if remove!=0||add!=0{ops.push((at,remove,add));}
            let Some(n)=bytes[at..end].iter().position(|&b|b==b'\n')else{break;};
            at+=n+1;
        }
        if ops.is_empty(){return false;}
        let delta: isize=ops.iter().map(|&(_,remove,add)|add as isize-remove as isize).sum();
        if self.text.len().saturating_add_signed(delta)>MAX_TEXT{return false;}
        let mut replacement=String::with_capacity((end-start).saturating_add_signed(delta));
        let mut copied=start;
        for &(pos,remove,add) in &ops{
            replacement.push_str(&self.text[copied..pos]);
            if add!=0{replacement.push_str(&unit);}
            copied=pos+remove;
        }
        replacement.push_str(&self.text[copied..end]);
        let map=|index:usize|{
            let mut delta=0isize;
            for &(pos,remove,add) in &ops{
                if index<pos{break;}
                if index<pos+remove{return (pos as isize+delta+add as isize)as usize;}
                delta+=add as isize-remove as isize;
            }
            (index as isize+delta)as usize
        };
        let after=map(before.start)..map(before.end);
        let old=self.text[start..end].to_owned();
        let edit=Edit{start,old,new:replacement,before,reversed,after:after.clone(),after_reversed:reversed};
        if !self.insert(start..end,&edit.new){return false;}
        self.select(after,reversed);self.remember(edit);true
    }

    pub fn delete_logical_lines(&mut self)->bool{
        if self.composing(){return false;}
        let range=logical_lines(&self.text,self.selection.clone());
        range.is_some_and(|range|self.replace(range,""))
    }

    fn remember(&mut self, edit: Edit) {
        self.revision = self.revision.wrapping_add(1);
        self.redo.clear();
        self.undo.push(edit);
        while self.undo.len() > 128 ||
            self.undo.iter().map(|e| e.old.len() + e.new.len()).sum::<usize>() > 1024 * 1024 {
            self.undo.remove(0);
        }
    }

    pub fn delete(&mut self, projection: &Projection, backward: bool) -> bool {
        if self.composing() { return false; }
        let selection = self.selection.clone();
        if !selection.is_empty() { return self.replace(selection, ""); }
        let at = projection.view_at(selection.start);
        if let Some((image,_)) = projection.images().find(|(image, span)| {
            if backward { at == span.end && selection.start >= image.source.end }
            else { at == span.start && selection.start <= image.source.start }
        }) {
            // A following combining mark must not be joined to the projected U+FFFC.
            // Delete exactly the source of the adjacent image, not its neighboring text.
            return self.replace(image.source.clone(), "");
        }
        let range = if backward { previous_grapheme(&projection.text, at)..at }
            else { at..next_grapheme(&projection.text, at) };
        if range.is_empty() { return false; }
        let exact = projection.source_range(range);
        self.replace(exact, "")
    }

    pub fn undo(&mut self, redo: bool) -> bool {
        if self.composing() { return false; }
        let Some(edit) = (if redo { self.redo.pop() } else { self.undo.pop() }) else { return false; };
        let now = if redo { &edit.old } else { &edit.new };
        let next = if redo { &edit.new } else { &edit.old };
        if !self.insert(edit.start..edit.start + now.len(), next) { return false; }
        if redo { self.select(edit.after.clone(), edit.after_reversed); self.undo.push(edit); }
        else { self.select(edit.before.clone(), edit.reversed); self.redo.push(edit); }
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub fn mark(&mut self, initial: Range<usize>, value: &str, proposed: Option<Range<usize>>) {
        if self.composition.is_none() {
            let Some(original) = self.text.get(initial.clone()).map(str::to_owned) else { return; };
            self.composition = Some(Composition { range: initial, original, before: self.selection.clone(), reversed: self.reversed() });
        }
        let old = self.composition.as_ref().expect("composition").range.clone();
        if !self.insert(old.clone(), value) { return; }
        self.composition.as_mut().expect("composition").range = old.start..old.start + value.len();
        let offsets = proposed.map(|r| bytes_at_utf16(value, r.start)..bytes_at_utf16(value, r.end))
            .unwrap_or(value.len()..value.len());
        self.select(old.start + offsets.start..old.start + offsets.end, false);
    }

    pub fn finish_composition(&mut self, final_text: Option<&str>) -> bool {
        let Some(mut composing) = self.composition.take() else { return false; };
        if let Some(value) = final_text {
            if !self.insert(composing.range.clone(), value) {
                self.composition = Some(composing);
                return false;
            }
            composing.range.end = composing.range.start + value.len();
        }
        let value = self.text[composing.range.clone()].to_owned();
        let changed = value != composing.original;
        let at = composing.range.end;
        self.select(at..at, false);
        if changed {
            self.remember(Edit { start: composing.range.start, old: composing.original, new: value,
                before: composing.before, reversed: composing.reversed, after: self.selection.clone(),after_reversed:false });
        }
        changed
    }

    pub fn cancel_composition(&mut self) {
        if let Some(phase) = self.composition.take() {
            self.insert(phase.range, &phase.original);
            self.select(phase.before, phase.reversed);
        }
    }

    pub fn committed(&self) -> String {
        let mut text = self.text.clone();
        if let Some(phase) = &self.composition { text.replace_range(phase.range.clone(), &phase.original); }
        text
    }
}

/// Half-open selection: a next line at selection.end is not touched.
/// A terminal logical row without its own EOL consumes its preceding EOL
/// instead, including both bytes of CRLF. Visual wrapping is irrelevant.
fn logical_lines(text:&str, selection:Range<usize>)->Option<Range<usize>>{
    if text.is_empty()||text.get(selection.clone()).is_none(){return None;}
    let bytes=text.as_bytes();
    let mut start=bytes[..selection.start].iter().rposition(|&b|b==b'\n').map_or(0,|n|n+1);
    let touched=if selection.is_empty(){selection.end}else{selection.end-1};
    let end=if let Some(n)=bytes[touched..].iter().position(|&b|b==b'\n'){
        touched+n+1
    }else{
        if start>0{
            start-=1;
            if start>0 && bytes[start-1]==b'\r'{start-=1;}
        }
        bytes.len()
    };
    (start<end).then_some(start..end)
}

pub fn char_boundary(text: &str, mut offset: usize) -> usize {
    offset = offset.min(text.len());
    while !text.is_char_boundary(offset) { offset -= 1; }
    offset
}

pub fn grapheme_boundary(text: &str, byte: usize) -> bool {
    let at = char_boundary(text,byte);
    at==byte && unicode_segmentation::GraphemeCursor::new(at,text.len(),true)
        .is_boundary(text,0).unwrap_or(false)
}
pub fn previous_grapheme(text: &str, byte: usize) -> usize {
    unicode_segmentation::GraphemeCursor::new(char_boundary(text,byte),text.len(),true)
        .prev_boundary(text,0).ok().flatten().unwrap_or(0)
}
pub fn next_grapheme(text: &str, byte: usize) -> usize {
    unicode_segmentation::GraphemeCursor::new(char_boundary(text,byte),text.len(),true)
        .next_boundary(text,0).ok().flatten().unwrap_or(text.len())
}
pub fn bytes_at_utf16(text: &str, target: usize) -> usize {
    let mut count = 0;
    for (at, ch) in text.char_indices() {
        if count == target || count + ch.len_utf16() > target { return at; }
        count += ch.len_utf16();
    }
    text.len()
}
pub fn utf16_at_bytes(text: &str, byte: usize) -> usize { text[..char_boundary(text, byte)].encode_utf16().count() }

pub fn label(text: &str, cap: usize) -> String {
    text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or("")
        .trim_start_matches(['#', '>', ' ', '\t']).graphemes(true).take(cap)
        .scan(0usize, |size, piece| { *size += piece.chars().count(); (*size <= cap).then_some(piece) }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(text: &str) -> (Projection, Range<usize>) {
        let projection = Projection::from_source(text, false, None);
        let range = projection.images().next().unwrap().0.source.clone();
        (projection, range)
    }

    #[test]
    fn tab_is_one_source_byte_and_one_display_caret_unit() {
        let mut doc=Document::new("中🎵文".into());
        let start="中".len();
        let end="中🎵".len();
        doc.select(start..end,true);
        assert!(doc.replace(doc.selection.clone(),"\t"));
        assert_eq!(doc.text(),"中\t文");
        let p=doc.project();
        assert_eq!(p.text,"中\u{2003}文");
        assert_eq!(p.source_range(p.view_range(start..start+1)),start..start+1);
        assert_eq!(p.view_at(start+1)-p.view_at(start),"\u{2003}".len());
        assert!(doc.delete(&p,true));
        assert_eq!(doc.text(),"中文");
        assert!(doc.undo(false));
        assert_eq!(doc.text(),"中\t文");
        assert!(doc.undo(false));
        assert_eq!(doc.text(),"中🎵文");
        assert_eq!(doc.selection,start..end);
        assert!(doc.reversed());
    }

    #[test]
    fn lists_project_standard_ordinals_and_checkmarks_without_rewriting_active_source() {
        let source="1. [ ] 一\n1. [x] 二\n\n- item\n\n> quote";
        let parsed=Parsed::parse(source);
        let rendered=parsed.project(source,false,None,None);
        assert!(rendered.text.contains("1. ☐ 一\n2. ☑ 二"));
        assert!(rendered.text.contains("• item"));
        assert!(rendered.text.contains("│ quote"));
        let at=source.find('二').unwrap();
        let unit=parsed.unit(source,at);
        assert!(parsed.project(source,false,Some(&unit),None).text.contains("2. ☑ 二"));
        assert_eq!(parsed.project(source,true,None,None).text,source);
    }

    #[test]
    fn task_prefix_column_is_stable_in_active_and_inactive_rows(){
        let source="9. [ ] **One**\n10. [x] Two\n   - [X] nested\n   - [ ] same";
        let parsed=Parsed::parse(source);
        let preview=parsed.project(source,false,None,None);
        assert!(preview.text.starts_with(" 9. ☐ One\n10. ☑ Two"));
        let active=parsed.unit(source,source.find("One").unwrap());
        let edited=parsed.project(source,false,Some(&active),None);
        assert!(edited.text.starts_with(" 9. ☐ **One**\n10. ☑ Two"));
        let raw=parsed.project(source,true,None,None);
        assert_eq!(raw.text,source);
        for task in &preview.tasks{
            let before=preview.pieces.iter().filter(|p|p.source.end<=task.task.marker.start&&p.style&TASK_PREFIX!=0).last().unwrap();
            assert_eq!(before.style&DONE,0);
        }
        let order=preview.pieces.iter().filter(|p|p.style&TASK_PREFIX!=0)
            .map(|p|&preview.text[p.view.clone()]).collect::<Vec<_>>();
        assert_eq!(&order[..2],&[" 9.","10."]);
        let bullet="- [ ] same\n- [x] same";
        let p=Parsed::parse(bullet);
        let initial=p.project(bullet,false,None,None);
        let active=p.unit(bullet,1);
        assert_eq!(p.project(bullet,false,Some(&active),None).text,initial.text);
    }

    #[test]
    fn task_controls_preserve_source_rich_body_and_nesting() {
        let source="1. [ ] **One**\n   - [X] child\n2. [x] **Done** and [label](local)\n\nplain [ ] text\n\n~~~\n- [ ] code\n~~~\n\n    - [ ] indented";
        let parsed=Parsed::parse(source);
        assert_eq!(parsed.tasks.len(),3);
        assert_eq!(parsed.tasks.iter().map(|t|&source[t.marker.clone()]).collect::<Vec<_>>(),vec!["[ ]","[X]","[x]"]);
        let view=parsed.project(source,false,None,None);
        assert_eq!(view.tasks.len(),3);
        assert!(view.tasks.iter().all(|t|t.graphical && &view.text[t.view.clone()]==if t.task.checked{"☑"}else{"☐"}));
        for t in &view.tasks {
            assert!(view.pieces.iter().filter(|p|overlaps(&p.source,&t.task.marker)).all(|p|p.style&BOX!=0&&p.style&DONE==0));
            assert!(view.pieces.iter().filter(|p|overlaps(&p.source,&t.task.body)).all(|p|(p.style&DONE!=0)==t.task.checked));
        }
        assert!(view.pieces.iter().any(|p|p.style&(DONE|BOLD)==(DONE|BOLD) && &view.text[p.view.clone()]=="Done"));
        assert!(view.pieces.iter().any(|p|p.style&(DONE|LINK)==(DONE|LINK) && &view.text[p.view.clone()]=="label"));
        let active=parsed.unit(source,source.find("**One**").unwrap()+3);
        assert!(parsed.project(source,false,Some(&active),None).text.contains("☐ **One**"));
        let raw=parsed.project(source,true,None,None);
        assert_eq!(raw.text,source);
        assert!(raw.tasks.iter().all(|t|!t.graphical&&raw.text[t.view.clone()]==source[t.task.marker.clone()]));
        // An explicitly empty task still exposes a checkbox, not a raw
        // accidental match inside indented code or prose.
        let empty=Parsed::parse("- [ ] \n\n- plain [ ]\n\n    code [ ]");
        assert_eq!(empty.tasks.len(),1);
        assert!(Parsed::parse("~~~\n- [ ] \n~~~").tasks.is_empty());
    }

    #[test]
    fn task_click_is_one_checked_byte_one_undo_and_keeps_selection(){
        let source="1. [ ] **中**\n2. [X] second";
        let mut doc=Document::new(source.into());
        let range=source.find("second").unwrap()..source.len();
        doc.select(range.clone(),true);
        let marker=Parsed::parse(source).tasks[0].clone();
        assert!(doc.toggle_task(&marker));
        let checked=source.replacen("[ ]","[x]",1);
        assert_eq!(doc.text(),checked);
        assert_eq!(doc.selection,range);
        assert!(doc.reversed());
        assert!(!doc.toggle_task(&marker)); // stale state cannot undo a newer edit
        assert!(doc.undo(false));
        assert_eq!(doc.text(),source);
        assert!(doc.reversed());
        assert!(doc.undo(true));
        assert_eq!(doc.text(),checked);
        assert!(doc.reversed());
        let done=Parsed::parse(doc.text()).tasks[0].clone();
        assert!(doc.toggle_task(&done));
        assert_eq!(doc.text(),source);
        assert_eq!(doc.selection,range);
        let upper=Parsed::parse(doc.text()).tasks[1].clone();
        assert!(doc.toggle_task(&upper));
        assert!(doc.undo(false));
        assert_eq!(doc.text(),source); // uppercase marker preserved by undo
        doc.mark(0..0,"ni",None);
        assert!(!doc.toggle_task(&marker));
        assert_eq!(doc.committed(),source);
    }

    #[test]
    fn indentation_preserves_unicode_crlf_and_half_open_reversed_selection(){
        let source="头\r\n甲😀\r\n\t乙\r\n尾";
        let mut doc=Document::new(source.into());
        let a=source.find('甲').unwrap();let b=source.find('尾').unwrap();
        doc.select(a..b,true);
        assert!(doc.indent_lines(2,false,false));
        assert_eq!(doc.text(),"头\r\n  甲😀\r\n  \t乙\r\n尾");
        assert!(doc.reversed());
        let selected=doc.selection.clone();
        assert!(doc.indent_lines(2,false,true));
        assert_eq!(doc.text(),source);
        assert!(doc.undo(false));assert_eq!(doc.selection,selected);assert!(doc.reversed());
        assert!(doc.undo(false));assert_eq!(doc.text(),source);assert_eq!(doc.selection,a..b);
        assert!(doc.undo(true));assert_eq!(doc.selection,selected);
    }
    #[test]
    fn indentation_single_caret_blank_end_and_mixed_prefixes(){
        let mut doc=Document::new("  hello\n\tworld\n".into());
        doc.move_to(4,false);assert!(doc.indent_lines(4,false,true));assert_eq!(doc.text(),"hello\n\tworld\n");
        assert_eq!(doc.cursor(),2);
        doc.move_to(doc.text().find("world").unwrap()+2,false);
        assert!(doc.indent_lines(2,true,true));assert_eq!(doc.text(),"hello\nworld\n");
        doc.move_to(doc.text().len(),false);
        assert!(doc.indent_lines(2,true,false));assert_eq!(doc.text(),"hello\nworld\n\t");
        assert!(doc.indent_lines(2,true,true));assert_eq!(doc.text(),"hello\nworld\n");
        doc.mark(0..0,"ni",None);assert!(!doc.indent_lines(2,false,false));
        let mut empty=Document::new(String::new());
        assert!(!empty.indent_lines(2,false,true));
        assert!(empty.indent_lines(2,false,false));assert_eq!(empty.text(),"  ");
    }

    #[test]
    fn delete_logical_lines_handles_unicode_blank_rows_eof_crlf_and_undo(){
        for (text,needle,expected) in [
            ("a\r\n中😀\r\nz","😀","a\r\nz"),
            ("a\r\n中😀","😀","a"),
            ("a\n\nb","\nb","a\nb"),
            ("a\r\nb\r\n","", "a\r\nb"),
            ("one","one",""),
            ("one\nnext","one","next"),
            ("a\r\nb","\r\nb","b"),
        ]{
            let mut doc=Document::new(text.into());
            let at=if needle.is_empty(){text.len()}else{text.find(needle).unwrap()};
            doc.select(at..at,false);
            assert!(doc.delete_logical_lines(),"{text:?}");
            assert_eq!(doc.text(),expected,"{text:?} at {at}");
            assert!(doc.undo(false));
            assert_eq!(doc.text(),text);
            assert_eq!(doc.selection,at..at);
            assert!(doc.undo(true));
            assert_eq!(doc.text(),expected);
        }
        let mut empty=Document::new(String::new());
        assert!(!empty.delete_logical_lines());
        let mut ime=Document::new("one\n二".into());
        ime.mark(0..0,"ni",None);
        assert!(!ime.delete_logical_lines());
        assert_eq!(ime.committed(),"one\n二");
    }

    #[test]
    fn delete_selection_respects_exclusive_next_row_and_reversed_undo(){
        let source="head\r\n甲long line\r\nsecond\r\ntail";
        let a=source.find("long").unwrap();
        let b=source.find("tail").unwrap();
        let mut doc=Document::new(source.into());
        doc.select(a..b,true);
        assert!(doc.delete_logical_lines());
        assert_eq!(doc.text(),"head\r\ntail");
        assert!(doc.undo(false));
        assert_eq!(doc.text(),source);
        assert_eq!(doc.selection,a..b);
        assert!(doc.reversed());
        doc.select(a..source.len(),false);
        assert!(doc.delete_logical_lines());
        assert_eq!(doc.text(),"head");
    }

    #[test]
    fn active_source_reveals_completed_markdown_without_mutating_other_units() {
        let text="**重点** 以及 [链接](local)\n\n# 下一行\n![图](../assets/x.png)";
        let tree=Parsed::parse(text);
        let active=tree.unit(text,"**重点**".len());
        let open=tree.project(text,false,Some(&active),None);
        assert!(open.text.starts_with("**重点** 以及 [链接](local)"));
        assert!(open.text.contains("\n下一行"));
        assert_eq!(open.images().count(),1);
        let preview=tree.project(text,false,None,None);
        assert!(preview.text.starts_with("重点 以及 链接"));
        assert_eq!(tree.project(text,true,None,None).text,text);
        assert_eq!(open.source_at(open.view_at("**重".len()),true),"**重".len());
    }

    #[test]
    fn fenced_code_has_block_style_and_source_is_visible_during_edit(){
        let source="before\n\n~~~rust\nlet n = 3;\n\nx\n~~~\n\ninline \x60y\x60";
        let tree=Parsed::parse(source);
        let preview=tree.project(source,false,None,None);
        assert!(!preview.text.contains("~~~rust"));
        assert!(preview.pieces.iter().any(|p|p.style&BLOCK_CODE!=0&&preview.text[p.view.clone()].contains("let n")));
        let active=tree.unit(source,source.find("let n").unwrap());
        let editing=tree.project(source,false,Some(&active),None);
        assert!(editing.text.contains("~~~rust\nlet n"));
        assert!(editing.pieces.iter().any(|p|p.style&(BLOCK_CODE|CODE)==(BLOCK_CODE|CODE)&&editing.text[p.view.clone()].contains("~~~rust")));
        assert_eq!(tree.project(source,true,None,None).text,source);
        assert!(preview.pieces.iter().any(|p|p.style&CODE!=0&&p.style&BLOCK_CODE==0 && &preview.text[p.view.clone()]=="y"));
    }

    #[test]
    fn fenced_unit_and_image_object_have_distinct_local_source_rules() {
        let text="前 ![图](../assets/x.png) 末\n\n```rs\nlet x=7;\n```\n\n完";
        let tree=Parsed::parse(text);
        let line=tree.unit(text,0);
        assert_eq!(tree.project(text,false,Some(&line),None).images().count(),1);
        let picture=tree.project(text,false,None,None).images().next().unwrap().0.source.clone();
        let literal=tree.project(text,false,Some(&line),Some(&picture));
        assert!(literal.text.contains("![图](../assets/x.png)"));
        let fence=tree.unit(text,text.find("x=7").unwrap());
        assert!(text[fence.clone()].starts_with("```rs"));
        assert!(text[fence].ends_with("```"));
    }

    #[test]
    fn selected_and_adjacent_delete_is_one_transaction() {
        let raw = "甲 ![截图](../assets/a.png) 乙\n\n![再用](../assets/a.png)";
        for (selected, backward) in [(true,false),(true,true),(false,false),(false,true)] {
            let mut doc = Document::new(raw.into());
            let (render, span) = image(raw);
            let caret = if backward { span.end } else { span.start };
            if selected { doc.select(span.clone(), false); } else { doc.move_to(caret, false); }
            assert!(doc.delete(&render, backward));
            assert_eq!(doc.text(), "甲  乙\n\n![再用](../assets/a.png)");
            assert!(doc.undo(false));
            assert_eq!(doc.text(), raw);
            assert!(doc.undo(true));
            assert_eq!(doc.text(), "甲  乙\n\n![再用](../assets/a.png)");
        }
    }

    #[test]
    fn next_to_an_image_does_not_delete_a_neighboring_combining_character() {
        let source = "甲![图](../assets/fig.png)\u{0301}乙";
        let (view,span) = image(source);
        let mut doc = Document::new(source.into());
        doc.move_to(span.start,false);
        assert!(doc.delete(&view,false));
        assert_eq!(doc.text(),"甲\u{0301}乙");
        assert!(doc.undo(false));
        assert_eq!(doc.text(),source);
    }

    #[test]
    fn quote_code_reference_and_invalid_syntax_do_not_guess() {
        let raw = "> ![这里][img]\n\n\x60![不是图片](../assets/ignored.png)\x60\n\n[img]: ../assets/a.png\n";
        let (proj, r) = image(raw);
        assert_eq!(proj.images().count(), 1);
        assert_eq!(&raw[r.clone()], "![这里][img]");
        let mut doc = Document::new(raw.into());
        doc.select(r, false);
        assert!(doc.delete(&proj, true));
        assert!(doc.text().ends_with("[img]: ../assets/a.png\n"));
        assert!(doc.text().contains("![不是图片]"));
        assert_eq!(Projection::from_source("![未闭合](../assets", false, None).images().count(), 0);
    }

    #[test]
    fn projection_preserves_unicode_and_atomic_selection_across_objects() {
        let raw = "中 e\u{301} ![A](../assets/1.png) 👩‍💻 尾";
        let mut doc = Document::new(raw.into());
        let view = doc.project();
        let graphic = view.images().next().unwrap().1.clone();
        let from = view.text.find("e\u{301}").unwrap();
        let to = view.text.find(" 尾").unwrap();
        assert!(from < graphic.start && to > graphic.end);
        doc.select(view.source_range(from..to), false);
        assert!(doc.delete(&view, true));
        assert_eq!(doc.text(), "中  尾");
        assert!(doc.undo(false));
        let at = doc.text().find(" 👩").unwrap();
        assert_eq!(utf16_at_bytes(doc.text(), at), doc.text()[..at].encode_utf16().count());
        assert_eq!(bytes_at_utf16(doc.text(), utf16_at_bytes(doc.text(), at)), at);
    }

    #[test]
    fn ime_candidate_does_not_delete_image_or_become_durable_before_commit() {
        let raw = "![A](../assets/a.png)";
        let mut doc = Document::new(raw.into());
        doc.mark(0..0, "ni", None);
        let view = doc.project();
        assert!(!doc.delete(&view, true));
        assert_eq!(doc.committed(), raw);
        assert!(doc.finish_composition(Some("你")));
        assert_eq!(doc.text(), format!("你{raw}"));
        assert!(doc.undo(false));
        assert_eq!(doc.text(), raw);
    }

    #[test]
    fn local_source_escape_preserves_other_image_objects() {
        let mut doc = Document::new("![A](../assets/a.png)\n![B](../assets/b.png)".into());
        let projection = doc.project();
        let literal = projection.images().next().unwrap().0.source.clone();
        doc.open_literal(literal.clone());
        assert_eq!(doc.project().images().count(), 1);
        assert!(doc.project().text.starts_with("![A]"));
        doc.move_to(doc.text().len(), false);
        assert_eq!(doc.project().images().count(), 2);
    }
}
