//! Percentages use integer steps. The owner decides live preview vs explicit apply.
use gpui::{prelude::*,canvas,div,px,rgb,AnyElement,Bounds,Context,MouseButton,MouseDownEvent,MouseMoveEvent,Pixels};
use std::{cell::Cell,rc::Rc};

fn quantize(x:f32,min:u8,step:u8)->u8{
    let steps=(100-min)/step;
    min+(x.clamp(0.,1.)*steps as f32).round() as u8*step
}
pub fn slider<V:'static>(id:&'static str,min:u8,step:u8,value:u8,cx:&Context<V>,set:impl Fn(&mut V,u8,&mut Context<V>)+Copy+'static)->AnyElement{
    let b=Rc::new(Cell::new(None::<Bounds<Pixels>>));let slot=b.clone();
    let f=(value.clamp(min,100)-min) as f32/(100-min) as f32;
    let update=move |this:&mut V,x:Pixels,cx:&mut Context<V>|{
        if let Some(r)=b.get(){let d=f32::from(r.size.width);if d>0.{let p=quantize(f32::from(x-r.origin.x)/d,min,step);set(this,p,cx);cx.notify();}}
    };
    let click=update.clone();
    div().flex().gap_2().items_center()
        .child(div().id(id).relative().w(px(180.)).h(px(30.)).flex().items_center().cursor_pointer()
            .child(div().w_full().h(px(5.)).rounded_full().bg(rgb(0xc9d6e7))
              .child(div().w(px(f*180.)).h_full().rounded_full().bg(rgb(0x2864d9))))
            .child(div().absolute().left(px(f*166.)).top(px(8.)).size(px(14.)).rounded_full().bg(rgb(0x2052bf)).border_2().border_color(rgb(0xffffff)))
            .child(canvas(move|r,_,_|slot.set(Some(r)),|_,_,_,_|{}).absolute().size_full())
            .on_mouse_down(MouseButton::Left,cx.listener(move|this,e:&MouseDownEvent,_,cx|click(this,e.position.x,cx)))
            .on_mouse_move(cx.listener(move|this,e:&MouseMoveEvent,_,cx|if e.pressed_button==Some(MouseButton::Left){update(this,e.position.x,cx);})))
        .child(format!("{value}%")).into_any_element()
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn percentage_steps(){assert_eq!(quantize(-0.4,10,5),10);assert_eq!(quantize(0.444,10,5),50);assert_eq!(quantize(1.4,10,5),100);assert_eq!(quantize(0.875,60,1),95);}
}
