'use strict';
const invoke=(op,data=null)=>window.__TAURI__.core.invoke('request',{op,data});
const sessions=document.getElementById('sessions');
const message=document.getElementById('message');
let last='';
async function tick(){
  if(document.hidden)return;
  try{
    const items=(await invoke('monitor')).sessions||[];
    const next=JSON.stringify(items);
    if(last===next)return;
    last=next;
    sessions.replaceChildren(...items.map((s,i)=>{
      const b=document.createElement('button');
      b.textContent=(i+1)+'. '+s.title;
      b.dataset.action=s.pid+':'+s.hwnd;
      return b;
    }));
    message.textContent=items.length?'':'尚无活动会话';
  }catch(e){message.textContent=String(e);}
}
document.addEventListener('click',async e=>{
  const action=e.target.dataset.action;
  if(!action)return;
  message.textContent='';
  try{await invoke('activate',action);}catch(err){message.textContent=String(err);}
});
tick();
setInterval(tick,2000);
