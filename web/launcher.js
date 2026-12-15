'use strict';
let group = '', search = '';
const library = () => view.prefs.library;
const itemAt = id => library().items.find(i=>i.id===id);
const unlocked = () => { if (library().locked) throw new Error('请先解锁启动台'); };
const changeLibrary = fn => save(p => fn(p.library));
const fileName = target => {
  try {return new URL(target).hostname || target.split(/[\\/]/).pop();}
  catch {return target.split(/[\\/]/).filter(Boolean).pop() || target;}
};
function drawLauncher() {
  const l=library(), lock=l.locked;
  if(!l.groups.includes(group)) group='';
  setHeaders(btn('manage-groups','分组', '',lock?'disabled':'') +
    btn('lock',lock?'解锁':'锁定') + btn('library','更多') +
    btn('add',icon('add')+'添加','primary',lock?'disabled':''));
  $('page').innerHTML=`<div class="search"><input type="search" id="query" aria-label="搜索启动项"
    placeholder="名称、拼音或首字母，回车打开首项" value="${esc(search)}"></div>
    <div class="tabs">${['',...l.groups].map(g=>btn('group',esc(g||'全部'),g===group?'active':'',`data-group="${esc(g)}"`)).join('')}</div>
    <div id="items"></div>`;
  $('query').oninput=()=>{search=$('query').value;drawItems();};
  $('query').onkeydown=e=>{
    if(e.key==='Enter'&&!e.isComposing) $('items').querySelector('.run')?.click();
    if(e.key==='Escape') {search=$('query').value='';drawItems();}
  };
  drawItems();
  $('query').focus();
}
function drawItems() {
  const l=library(), q=search.trim().toLowerCase().replace(/\s+/g,'');
  const rank=i=>{
    if(!q) return 1;
    const n=i.name.toLowerCase().replace(/\s+/g,'');
    if(n===q) return 10;
    if(n.startsWith(q)) return 8;
    if(n.includes(q)) return 6;
    if((view.keys[i.id]||[]).some(k=>k.startsWith(q))) return 4;
    if((view.keys[i.id]||[]).some(k=>k.includes(q))) return 3;
    let at=0;
    for(const c of n) if(q[at]===c) at++;
    return at===q.length ? 2 : Number(i.target.toLowerCase().includes(q));
  };
  const filtered=l.items.filter(i=>!group||i.group===group).map(i=>[i,rank(i)])
    .filter(([,r])=>r>0).sort(([a,ar],[b,br])=>br-ar || Number(b.pinned)-Number(a.pinned));
  const node=$('items');
  if(!filtered.length) {
    node.innerHTML=empty('launcher',search?'没有匹配的项目':'把常用工具放在这里',
        search?'试试换个名称、首字母或分组。':'拖入本机应用、文件或文件夹，或手动添加网址。只有点击或按下对应快捷键才会打开。',
        !l.locked&&!search?btn('add','添加启动项','primary')+' '+btn('catalog','查找本机应用'):'');
    return;
  }
  node.innerHTML=`<div class="hint">${filtered.length} 项 · ${l.locked?'布局已锁定':'拖动 ⠿ 排序或移到分组，点 ••• 编辑'}</div><div class="tiles ${l.compact?'compact':''}">`+
    filtered.map(([i])=>`<div class="tile" data-id="${esc(i.id)}">
    ${!l.locked&&!search?btn('drag','⠿','drag quiet','data-drag title="拖动排序或移到分组" aria-label="拖动排序或移到分组"'):''}
    ${i.pinned?'<span class="pin">★</span>':''}
    ${btn('run',glyph(/^https?:/i.test(i.target)?'web':/\.(exe|app|lnk)$/i.test(i.target)?'launcher':'file')+
      `<strong>${esc(i.name)}</strong>`, 'run', `title="${esc(i.target)}"`)}
    ${!l.locked?btn('edit','•••','edit quiet','aria-label="编辑或排序"'):''}</div>`).join('')+'</div>';
  reorderHandles();
}
function editItem(i) {
  unlocked();
  const l=library();
  editor(i?'编辑启动项':'添加启动项',
    field('名称','name',i?.name,'maxlength="80" placeholder="留空则取目标名称"')+
    `<div class="field"><label for="target">路径或网址</label><div class="row"><input required id="target" name="target" value="${esc(i?.target)}">
      ${btn('pick-file','文件')+btn('pick-folder','文件夹')}</div></div>
      <label class="field">分组<select name="group">${options(l.groups,i?.group||group||l.groups[0])}</select></label>` +
    field('全局快捷键 · 按组合键录入，退格清除','hotkey',i?.hotkey,'class="key"')+
    `<div class="choices">${toggle('置顶并显示在托盘（最多 5 项）',i?.pinned,'name="pinned"',true)}</div>`+
    (i?`<div class="bar">${btn('up','前移')+btn('down','后移')+btn('reveal','所在目录','',/^https?:/i.test(i.target)?'disabled':'')+btn('remove','移除','danger')}</div>`:''),
    async f=>{
      const target=f.get('target').trim();
      const entry={id:i?.id || await api('id'),group:f.get('group'),name:f.get('name').trim()||fileName(target),
        target,hotkey:f.get('hotkey'),pinned:f.has('pinned')};
      await changeLibrary(lib=>{ if(i) lib.items[lib.items.findIndex(v=>v.id===i.id)]=entry; else lib.items.push(entry); });
    });
  keyField($('fields').querySelector('.key'));
  $('fields').onclick=safe(async e=>{
    const what=e.target.closest('button')?.dataset.do;
    if(what?.startsWith('pick-')) {
      const v=await choose(what.slice(5));
      if(v) $('target').value=v;
    }
    if(what==='reveal') await api('launch',{id:i.id,reveal:true});
    if(what==='remove') confirmAction('移除启动项','只移除快捷入口，不删除原文件。',()=>changeLibrary(lib=>{
      lib.items=lib.items.filter(v=>v.id!==i.id);
    }),'移除');
    if(['up','down'].includes(what)){
      await changeLibrary(lib=>{
        const a=lib.items,from=a.findIndex(v=>v.id===i.id), step=what==='up'?-1:1;
        let to=from+step;
        while(a[to]&&(a[to].pinned!==i.pinned || (group&&a[to].group!==i.group))) to+=step;
        if(a[to]) [a[from],a[to]]=[a[to],a[from]];
      });
      $('modal').close();
    }
  });
}
function manageGroups() {
  unlocked();
  const original = library().groups;
  const groups=original.map((name,id)=>({name,id}));
  editor('整理分组','<div id="group-rows"></div><div class="bar">'+btn('new-group','新建分组')+'</div>'+
    '<p>删除分组不会删除项目，组内项目将移到新的首组。</p>', async()=>{
    await changeLibrary(l=>{
      l.groups=groups.map(g=>g.name.trim());
      l.items.forEach(i=>{i.group=groups.find(g=>original[g.id]===i.group)?.name.trim() || l.groups[0];});
    });
  });
  const render=()=>{
    $('group-rows').innerHTML=groups.map((g,i)=>`<div class="line" data-index="${i}">
      <input aria-label="分组名称" required maxlength="40" value="${esc(g.name)}">${btn('move-up','↑','square',!i?'disabled':'')}
      ${btn('remove-group','移除','quiet danger',groups.length<2?'disabled':'')}</div>`).join('');
  };
  render();
  $('fields').oninput=e=>{groups[+e.target.parentElement.dataset.index].name=e.target.value;};
  $('fields').onclick=e=>{
    const b=e.target.closest('button');
    if(!b) return;
    const idx=+b.parentElement.dataset.index;
    if(b.dataset.do==='new-group') groups.push({name:'',id:-1});
    if(b.dataset.do==='move-up'&&idx>0) [groups[idx],groups[idx-1]]=[groups[idx-1],groups[idx]];
    if(b.dataset.do==='remove-group'&&groups.length>1) groups.splice(idx,1);
    render();
  };
}
function libraryOptions(){
  editor('启动台选项',toggle('紧凑列表',library().compact,'name="compact"')+
    '<p>导出为本地 JSON，包含名称、分组和路径，不含全局按键。请勿公开含个人路径的文件。</p>'+
    `<div class="row">${btn('import','导入 Rolan / JSON','',library().locked?'disabled':'')+btn('export','导出启动台')+btn('organize','批量整理','',library().locked?'disabled':'')+btn('catalog','查找本机应用','',library().locked?'disabled':'')}</div>`,
    f=>changeLibrary(l=>l.compact=f.has('compact')));
  $('fields').onclick=safe(async e=>{
    const op=e.target.closest('button')?.dataset.do;
    if(op==='organize')return organize();
    if(op==='catalog')return selectApplications();
    if(!['export','import'].includes(op)) return;
    const data=await choose(op);
    if(!data) return;
    if(op==='export'){$('modal').close(); toast('已导出');return;}
    const l=data.library;
    editor('确认导入',`<p>将追加 ${l.items.length} 项，跳过 ${data.skipped} 项。仅导入可信来源，不自动执行或绑定快捷键。</p>`+
        l.items.map(i=>`<p>${esc(i.name)} · ${esc(i.target)}</p>`).join(''),()=>changeLibrary(lib=>{
          for(const g of l.groups) if(!lib.groups.includes(g)) lib.groups.push(g);
          for(const i of l.items) if(!lib.items.some(x=>x.target===i.target&&x.group===i.group)) lib.items.push(i);
        }),'追加');
  });
}
async function dropped(paths) {
  if(page!=='launcher'||!view.prefs.modules.launcher.enabled||$('modal').open) return;
  unlocked();
  editor('添加拖入的项目',`<p>即将添加到「${esc(group || library().groups[0])}」，不会移动或打开原文件。</p>`+
    paths.map(p=>`<p>${esc(p)}</p>`).join(''),async()=>{
      const entries=await Promise.all(paths.map(async target=>({id:await api('id'),name:fileName(target).slice(0,80),
        group:group||library().groups[0],target,pinned:false,hotkey:''})));
      await changeLibrary(l=>l.items.push(...entries));
    },'添加');
}
async function launcherAction(action, button) {
  const id=button.closest('[data-id]')?.dataset.id;
  switch(action){
    case 'run': return api('launch',{id});
    case 'catalog': return selectApplications();
    case 'group': group=button.dataset.group; return drawLauncher();
    case 'add': return editItem();
    case 'edit': return editItem(itemAt(id));
    case 'manage-groups': return manageGroups();
    case 'lock': return changeLibrary(l=>l.locked=!l.locked);
    case 'library': return libraryOptions();
  }
}

// Pointer capture works even when the native WebView consumes OS file-drop events.
// Only an explicit drag handle reorders; clicking the launch button never drags.
function reorderHandles() {
  const root=$('items');
  if(library().locked||search)return;
  for(const knob of root.querySelectorAll('[data-drag]')) {
    knob.onpointerdown=event=>{
      if(event.button!==0)return;
      const source=knob.closest('.tile');
      knob.setPointerCapture(event.pointerId);
      source.classList.add('sorting');
      let over;
      const clear=()=>{
        over?.classList.remove('drop-target');source.classList.remove('sorting');
        knob.onpointermove=knob.onpointerup=knob.onpointercancel=null;
      };
      knob.onpointermove=e=>{
        over?.classList.remove('drop-target');
        over=document.elementFromPoint(e.clientX,e.clientY)?.closest('.tile,[data-group]');
        if(over&&over!==source)over.classList.add('drop-target');
      };
      knob.onpointercancel=clear;
      knob.onpointerup=safe(async()=>{
        clear();
        if(!over||over===source)return;
        const id=source.dataset.id, dest=over.dataset.id, name=over.dataset.group;
        await changeLibrary(lib=>{
          const from=lib.items.findIndex(i=>i.id===id),to=lib.items.findIndex(i=>i.id===dest);
          if(from<0)return;
          if(name){lib.items[from].group=name;return;}
          if(to<0)return;
          if(lib.items[from].pinned!==lib.items[to].pinned)throw new Error('置顶区和普通区分别排序');
          const [i]=lib.items.splice(from,1);
          lib.items.splice(to,0,i);
        });
      });
    };
  }
}
function organize(){
  unlocked();
  const l=library();
  const items=l.items.filter(i=>!group||i.group===group);
  if(!items.length)return toast('本组暂无项目');
  editor('批量整理',`<label class="field">移到分组<select name="dest">${options(l.groups,group)}</select></label>
  <div class="bar">${btn('select-all','全选')+btn('delete-batch','移除选中','danger')}</div>
  <div class="check-list">${items.map(i=>toggle(i.name,false,`name="ids" value="${esc(i.id)}"`,true)).join('')}</div>`,
  async f=>{
    const ids=new Set(f.getAll('ids'));
    if(!ids.size)throw new Error('请先选择项目');
    await changeLibrary(l=>l.items.forEach(i=>{if(ids.has(i.id))i.group=f.get('dest');}));
  },'移动选中');
  $('fields').onclick=safe(async e=>{
    const op=e.target.closest('button')?.dataset.do;
    if(op==='select-all'){
      const checks=Array.from($('fields').querySelectorAll('[name="ids"]'));
      const mark=checks.some(c=>!c.checked);
      checks.forEach(c=>c.checked=mark);
    }
    if(op==='delete-batch'){
      const ids=new Set(new FormData($('editor')).getAll('ids'));
      if(!ids.size)throw new Error('请先选择项目');
      confirmAction('批量移除',`只移除选中的 ${ids.size} 个快捷入口，不会删除原文件。`,
        ()=>changeLibrary(l=>l.items=l.items.filter(i=>!ids.has(i.id))),'移除');
    }
  });
}

async function selectApplications(){
  unlocked();
  const before=generation;
  const list=await choose('catalog');
  if(before!==generation||page!=='launcher')return;
  if(!list?.length)return toast('未找到本机应用，也可以手动选择应用路径');
  const l=library();
  editor('查找本机应用',
    `<p>只列出${view.windows?'开始菜单快捷方式':'系统与用户应用目录'}，不会运行程序。选择要添加的项目。</p>
    <label class="field">目标分组<select name="group">${options(l.groups,group||l.groups[0])}</select></label>`+
    field('筛选','filter','','type="search" placeholder="输入应用名称"')+
    `<div class="check-list">${list.map((a,index)=>toggle(a.name,false,`name="ids" value="${index}" title="${esc(a.target)}"`,true)).join('')}</div>`,
    async f=>{
      const selected=f.getAll('ids').map(id=>list[+id]);
      if(!selected.length||selected.length>100)throw new Error('一次请选择 1–100 个应用');
      const group=f.get('group');
      const items=await Promise.all(selected.map(async item=>({...item,group,id:await api('id'),pinned:false,hotkey:''})));
      await changeLibrary(lib=>{
        for(const item of items)if(!lib.items.some(i=>i.group===group&&i.target===item.target))lib.items.push(item);
      });
    },'添加选中');
  $('fields').querySelector('[name="filter"]').oninput=e=>{
    const q=e.target.value.toLowerCase().trim();
    $('fields').querySelectorAll('.check-list label').forEach((el,i)=>el.hidden=!list[i].name.toLowerCase().includes(q));
  };
}
