'use strict';
const tools = {
  launcher:'按分组管理应用、文件夹和网址，支持拼音搜索、置顶与单项快捷键。',
  power:'按本地时间保持系统唤醒，出示文稿时可同时保持屏幕点亮。',
  remote:'管理加密连接库，在现有 Microsoft 远程桌面会话间快速切换。',
  wheel:'接收器切回电脑后，按正常基准检查并恢复滚轮模式。',
};
function nav(k){
  return btn('go',icon(k)+esc(titles[k])+(supported(k)?'':'<small>Win</small>'),page===k?'active':'',`data-page="${k}"`);
}
function moduleSwitch(k,login=false){
  const m=view.prefs.modules[k];
  return toggle(login?'登录时启动':'启用',login?m.login:m.enabled,
    `data-module="${k}" data-field="${login?'login':'enabled'}" ${(!supported(k)||(login&&!m.enabled))?'disabled':''}`,login);
}
function dashboard(){
  setHeaders(btn('go',icon('settings')+'设置与快捷键','','data-page="settings"'));
  const list=Object.keys(tools),active=list.filter(k=>view.prefs.modules[k].enabled);
  const pins=library().items.filter(i=>i.pinned).slice(0,5);
  $('page').innerHTML=`<div class="hero">
    <div class="title"><h2>${active.length} 项已启用</h2><span class="badge">${view.registered} 个快捷键生效</span></div>
    <p>${view.tray?'关闭窗口后仍在托盘运行。启用和登录时启动可分别调整。':'托盘不可用，关闭窗口将退出程序。'}</p>
    ${view.prefs.modules.launcher.enabled?`<div class="row">${btn('go',icon('launcher')+'打开启动台','primary','data-page="launcher"')}
      ${pins.map(i=>btn('pin',esc(i.name.slice(0,20)),'',`data-id="${esc(i.id)}"`)).join('')}</div>`:''}</div>
    <div class="deck">${list.map(k=>{
      const on=view.prefs.modules[k].enabled;
      return `<article class="card"><div class="title"><div class="row">${glyph(k)}<h2>${titles[k]}</h2></div>
        <span id="status-${k}" class="badge ${on?'on':''}">${supported(k)?(on?'已启用':'未启用'):'仅 Windows'}</span></div>
        <p>${tools[k]}</p>${supported(k)?`<div class="choices">${moduleSwitch(k)+moduleSwitch(k,true)}</div>`:''}
        <div class="bar"><span class="hint">${k==='launcher'?`${library().items.length} 个启动项`:k==='power'?`${view.prefs.plan.periods.length||'全天'} ${view.prefs.plan.periods.length?'个时段':''}`:k==='wheel'?'Logitech HID++':'Microsoft MSTSC'}</span>
          ${btn('go',supported(k)?'打开 →':'查看说明','quiet',`data-page="${k}"`)}</div></article>`;
    }).join('')}</div>`;
}
function settings(){
  setHeaders(btn('restore',view.blocked&&!view.backup?'恢复默认设置':'还原上一份配置','',view.backup||view.blocked?'':'disabled'));
  const actions={home:'打开工作台',launcher:'搜索启动台','power-toggle':'暂停 / 恢复保持唤醒',settings:'打开设置'};
  if(view.windows) Object.assign(actions,{remote:'打开远程桌面',previous:'上一个会话',next:'下一个会话',host:'返回本机',
    'wheel-pause':'暂停 / 恢复滚轮修复','wheel-fix':'按当前策略检查滚轮'},
    Object.fromEntries(Array.from({length:9},(_,i)=>['slot:'+(i+1),'切换至会话 '+(i+1)])));
  const pref=view.prefs;
  const reduce=matchMedia('(prefers-reduced-transparency: reduce), (forced-colors: active), (prefers-contrast: more)').matches;
  $('page').innerHTML=title('外观')+`<div class="list"><div class="line"><div class="body"><strong>流动玻璃</strong>
    <p>${reduce?'已按系统辅助功能降低透明度。':'工具栏与侧栏使用半透明材质。关闭恢复扁平界面，颜色跟随系统。'}</p></div>
    ${toggle(pref.glass?'开启':'关闭',pref.glass,'id="glass"')}</div></div>`+
    title('登录时启动',btn('sync','同步系统登录项'))+
    `<div class="list">${Object.keys(tools).filter(supported).map(k=>`<div class="line"><div class="body"><strong>${titles[k]}</strong></div>
      ${moduleSwitch(k)+moduleSwitch(k,true)}</div>`).join('')}</div>
      <p>单一系统登录项：${view.login===null?'无法读取':view.login?'已开启':'已关闭'}。登录时仅加载勾选模块，不会连接远程主机或打开启动项。</p>
      <p>手动打开工作台后加载所有已启用模块。最后一个自启动关闭时，自动撤销系统登录项。</p>`+
    title('全局快捷键',btn('save-keys','应用快捷键','primary'))+
    `<p>点输入框后按组合键，Backspace 或 Delete 清空。关闭模块后保留设置但释放按键。单个启动项在启动台设置。</p>
    <div class="list">${Object.entries(actions).map(([k,name])=>`<label class="line"><span class="body">${esc(name)}</span>
      <input class="key" data-bind="${esc(k)}" value="${esc(pref.keys[k])}"></label>`).join('')}</div>
    <div class="bar">${btn('save-keys','应用快捷键','primary')}</div>`;
  document.querySelectorAll('.key').forEach(keyField);
}
function draw(){
  generation++;
  document.body.dataset.page=page;
  document.body.classList.toggle('glass',view.prefs.glass);
  $('menu').innerHTML=nav('home')+'<label>常用</label>'+nav('launcher')+nav('power')+'<label>连接与设备</label>'+nav('remote')+nav('wheel');
  $('bottom').innerHTML=nav('settings');
  document.querySelector('nav .active')?.setAttribute('aria-current','page');
  $('resident').textContent=(view.windows?'Windows':'macOS')+' · '+(view.tray?'托盘常驻':'窗口模式');
  const message=view.error || (view.login!==null&&view.login!==view.expected?'系统登录项与设置不同，可在设置中重新同步。':'');
  $('warning').hidden=!message;
  $('warning').textContent=message;
  setHeaders();
  if(page==='home')dashboard();
  else if(page==='settings')settings();
  else if(!supported(page))$('page').innerHTML=empty(page,'此功能仅在 Windows 运行',
    page==='remote'?'此模块需要系统自带的 mstsc.exe 和 Windows DPAPI。macOS 不能直接接管 MSTSC 会话。':
    '此模块使用 Windows HID++ 驱动与 USB 通知。当前平台不会探测或写入接收器。');
  else if(!view.prefs.modules[page].enabled)$('page').innerHTML=empty(page,'尚未启用'+titles[page],tools[page],
      btn('enable','启用此模块','primary'));
  else if(page==='launcher')drawLauncher();
  else if(page==='power')drawPower();
  else if(page==='remote')safe(drawRemote)();
  else if(page==='wheel')drawWheel();
  safe(poll)();
}
async function go(next){
  if(!titles[next])return;
  if($('modal').open)$('modal').close();
  clearTimeout(toastTimer);
  $('toast').hidden=true;
  page=next;
  search='';
  $('content').scrollTop=0;
  view=await api('state');
  draw();
}
async function poll(){
  if(!view||document.hidden||!['home','power','wheel','remote'].includes(page))return;
  const before=generation;
  const live=await api('monitor',page);
  if(generation!==before)return;
  if(live.revision!==view.revision){await go(page);return;}
  status=live;
  if(page==='power'&&$('power-state'))$('power-state').textContent=live.power||'已暂停';
  if(page==='home'&&view.prefs.modules.power.enabled)$('status-power').textContent=live.power||'已暂停';
  if(page==='home'&&view.windows&&view.prefs.modules.wheel.enabled&&live.wheel)$('status-wheel').textContent=live.wheel.config?(live.wheel.config.dry_run?'只读':'已绑定'):'待采集';
  if(page==='wheel')updateWheel(live.wheel);
  if(page==='remote')drawSessions(live.sessions);
}
async function click(e){
  const b=e.target.closest('button[data-do]');
  if(!b||b.closest('dialog')||b.disabled)return;
  const op=b.dataset.do;
  if(op==='go')return go(b.dataset.page);
  if(op==='pin')return api('launch',{id:b.dataset.id});
  if(op==='enable')return save(p=>p.modules[page].enabled=true);
  if(op==='sync')return save(()=>{},true);
  if(op==='power-toggle'){await api('action','power-toggle');return poll();}
  if(op==='restore')return confirmAction('还原配置',view.blocked?'损坏文件将单独保留。没有上次快照时恢复默认值，并关闭所有模块。':'将恢复工作台布局、启动台和快捷键等偏好，不修改独立连接库和滚轮基准。',async()=>{
    view=await api('restore',{revision:view.revision});draw();
  },'还原');
  if(op==='save-keys'){
    const keys={};
    for(const input of document.querySelectorAll('[data-bind]'))if(input.value.trim()) keys[input.dataset.bind]=input.value.trim();
    await save(p=>p.keys=keys);
    return toast('快捷键已保存并应用');
  }
  if(page==='launcher')return launcherAction(op,b);
  if(page==='remote')return remoteAction(op,b);
  if(page==='wheel')return wheelAction(op,b);
}
async function change(e){
  const input=e.target;
  if(input.closest('dialog'))return;
  const key=input.dataset.module;
  if(key){
    const field=input.dataset.field;
    try {
      await save(p=>{
        const m=p.modules[key];m[field]=input.checked;
        if(!m.enabled)m.login=false;
      });
    } finally {
      document.querySelector('[data-module="'+key+'"][data-field="'+field+'"]')?.focus({preventScroll:true});
    }
    return;
  }
  if(input.id==='glass') {
    await save(p=>p.glass=input.checked);
    $('glass')?.focus({preventScroll:true});
    return;
  }
  if(input.id==='floating')return save(p=>p.floating=input.checked);
}
async function init(){
  document.addEventListener('click',safe(click));
  document.addEventListener('change',safe(change));
  document.addEventListener('visibilitychange',safe(poll));
  const listen=window.__TAURI__.event.listen;
  await Promise.all([
    listen('navigate',safe(({payload})=>go(payload))),
    listen('problem',({payload})=>toast(payload)),
    listen('monitor',safe(poll)),
    listen('dropped',safe(({payload})=>dropped(payload)))
  ]);
  await go('home');
  setInterval(safe(poll),2000);
}
init().catch(e=>{
  $('resident').textContent='初始化未完成';
  $('warning').hidden=false;
  $('warning').textContent=String(e);
});
