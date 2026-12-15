'use strict';
const $ = id => document.getElementById(id);
const esc = value => String(value ?? '').replace(/[&<>"']/g,c=>({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
const api = (op, data = null) => window.__TAURI__.core.invoke('request',{op,data});
const choose = op => window.__TAURI__.core.invoke('choose',{op});
const paths = {
  home:'M4 4h6v7H4z M14 4h6v4h-6z M4 15h6v5H4z M14 12h6v8h-6z',
  launcher:'M4 4h6v6H4z M14 4h6v6h-6z M4 14h6v6H4z M17 14v6 M14 17h6',
  power:'M12 3v9 M7 6a8 8 0 1 0 10 0',
  remote:'M3 4h18v13H3z M9 21h6 M12 17v4 M8 10h8 M13 7l3 3-3 3',
  wheel:'M6 9a6 6 0 0 1 12 0v6a6 6 0 0 1-12 0z M12 6v4',
  settings:'M3 7h3m6 0h9 M3 17h9m6 0h3 M6 7a3 3 0 1 0 6 0a3 3 0 1 0-6 0 M12 17a3 3 0 1 0 6 0a3 3 0 1 0-6 0',
  add:'M12 5v14 M5 12h14',
  file:'M5 3h9l5 5v13H5z M14 3v6h5 M9 13h6 M9 17h4',
  web:'M3 12a9 9 0 1 0 18 0a9 9 0 1 0-18 0 M3 12h18 M12 3c-5 6-5 12 0 18c5-6 5-12 0-18',
  run:'M6 4l13 8-13 8z',
};
const icon = key => `<svg viewBox="0 0 24 24" aria-hidden="true"><path d="${paths[key] || paths.file}"/></svg>`;
const glyph = k => `<span class="glyph ${k}">${icon(k)}</span>`;
const btn = (action, label, css = '', extra = '') =>
  `<button type="button" data-do="${esc(action)}" class="${css}" ${extra}>${label}</button>`;
const toggle = (label, checked, attrs = '', compact = false) =>
  `<label class="toggle"><input type="checkbox" ${compact ? '' : 'class="switch"'} ${checked?'checked':''} ${attrs}>${esc(label)}</label>`;
const title = (text,right='') => `<div class="section-title"><h2>${esc(text)}</h2><div class="row">${right}</div></div>`;
const field = (label, name, value = '', attrs = '') =>
  `<label class="field">${esc(label)}<input name="${name}" value="${esc(value)}" ${attrs}></label>`;
const options = (list, value) => list.map(v=>`<option ${v===value?'selected':''} value="${esc(v)}">${esc(v)}</option>`).join('');
const empty = (key, name, desc, actions='') => `<div class="empty">${glyph(key)}<h2>${esc(name)}</h2><p>${esc(desc)}</p>${actions}</div>`;
const copy = value => JSON.parse(JSON.stringify(value));
let view, page='home', status={}, toastTimer, submitting=false, generation=0;
const titles = {home:'工作台',launcher:'启动台',power:'保持唤醒',remote:'远程桌面',wheel:'滚轮恢复',settings:'设置'};
const supported = k => view.windows || !['remote','wheel'].includes(k);
function toast(text) {
  if ($('modal').open) { $('dialog-error').textContent=String(text); return; }
  clearTimeout(toastTimer);
  $('toast').textContent=String(text);
  $('toast').hidden=false;
  toastTimer=setTimeout(()=>$('toast').hidden=true,4300);
}
const safe = fn => (...args) => Promise.resolve().then(()=>fn(...args)).catch(e=>toast(e?.message || e));
function editor(name, html, submit, ok='保存') {
  $('dialog-title').textContent=name;
  $("fields").onclick=null; $("fields").oninput=null;
  $('fields').innerHTML=html+'<div role="alert" class="dialog-error" id="dialog-error"></div>';
  $('submit').textContent=ok;
  $('cancel').onclick=()=>$('modal').close();
  $('editor').onsubmit=e=>{
    e.preventDefault();
    if(submitting) return;
    submitting=true;
    $('submit').disabled=true;
    safe(async()=>{
      try {
        const fields = new FormData($('editor'));
        await submit(fields);
        $('modal').close();
      } finally {
        submitting=false;
        $('submit').disabled=false;
      }
    })();
  };
  if(!$('modal').open) $('modal').showModal();
}
const confirmAction = (name,text,fn,ok='确定')=>editor(name,`<p>${esc(text)}</p>`,fn,ok);
async function save(mutator, sync=false) {
  const prefs = copy(view.prefs);
  mutator(prefs);
  try {
    view=await api('save',{prefs,revision:view.revision,sync});
    draw();
  } catch(e) {
    if(!$('modal').open) draw();
    throw e;
  }
}
function keyField(input) {
  if (!input?.classList.contains('key')) return;
  input.placeholder='未设置';
  input.autocomplete='off';
  input.onkeydown = e => {
    if(e.key === 'Tab' || e.key === 'Escape') return;
    e.preventDefault();
    if(['Backspace','Delete'].includes(e.key)) { input.value=''; return; }
    if(['Control','Meta','Alt','Shift'].includes(e.key)) return;
    const mods=[];
    if(e.ctrlKey) mods.push('Ctrl');
    if(e.altKey) mods.push('Alt');
    if(e.shiftKey) mods.push('Shift');
    if(e.metaKey) mods.push(view.windows?'Win':'Cmd');
    if(!(e.metaKey||e.ctrlKey||e.altKey)) return toast('请按下含 Ctrl、Alt、⌘ 或 Win 的组合键');
    const code=e.code.replace(/^(Key|Digit)/,'');
    input.value=mods.concat(code).join('+');
  };
}
function setHeaders(actions=''){
  $('actions').innerHTML=actions;
  $('heading').textContent=titles[page];
}
