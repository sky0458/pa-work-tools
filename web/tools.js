'use strict';
function drawPower() {
  const spec = view.prefs.plan;
  setHeaders(btn('power-toggle','暂停 / 恢复'));
  $('page').innerHTML=`<div class="stack">
    <div class="hero"><div class="title"><h2 id="power-state">读取状态…</h2>${glyph('power')}</div>
      <p>阻止空闲休眠，但不控制锁屏，也不会模拟键盘或鼠标。暂停仅对本次运行生效。</p></div>
    <form class="card" id="plan">
      <label class="field">保持唤醒的时间段<textarea name="periods" rows="4" placeholder="09:00-12:00&#10;13:30-18:00">${esc(spec.periods.join('\n'))}</textarea></label>
      <p>按本机时间，每行一个时段。支持跨午夜，例如 22:00-01:00。留空表示全天。</p>
      ${toggle('同时保持屏幕点亮',spec.display,'name="display"')}
      <div class="bar"><span class="hint">退出后立即释放电源请求</span><button class="primary">保存时段</button></div>
    </form></div>`;
  $('plan').onsubmit=e=>{
    e.preventDefault();
    const f=new FormData(e.target);
    safe(()=>save(p=>{p.plan={periods:f.get('periods').split(/\n/).map(v=>v.trim()).filter(Boolean),display:f.has('display')};}))();
  };
}

const remote=(action,value=null)=>api('remote',{action,value});
let profiles={connections:[]};
async function saveProfiles(items) {
  await remote('save',{previous:profiles,profiles:{connections:items}});
  await drawRemote();
}
async function drawRemote(){
  const version=generation;
  setHeaders(btn('import-vault','导入')+btn('export-vault','加密导出')+btn('new-remote',icon('add')+'新建连接','primary'));
  $('page').innerHTML=`<div class="hero">${toggle('显示置顶会话切换器',view.prefs.floating,'id="floating"')}
    <p>使用系统 MSTSC，凭据由 Windows 管理。切换器可拖动，关闭或关闭此选项即可隐藏。</p></div>
    ${title('当前会话',btn('previous','上一个')+btn('next','下一个')+btn('host','返回本机'))}
    <div id="sessions"></div>${title('我的连接')}<div id="profiles"></div>`;
  const result=await remote('list');
  if(version!==generation||page!=='remote') return;
  profiles=result;
  $('profiles').innerHTML=profiles.connections.length?'<div class="list">'+profiles.connections.map((p,i)=>
    `<div class="line" data-index="${i}"><div class="body"><strong>${esc(p.name)}</strong><p>${esc(p.host)} · ${p.port}</p></div>
      ${btn('edit-remote','编辑')+btn('connect','连接','primary')}</div>`).join('')+'</div>':
    empty('remote','尚未保存连接','新建连接，或从同一 Windows 账户导出的加密文件中导入。');
}
function drawSessions(list) {
  if(!$('sessions'))return;
  const html=list?.length?'<div class="list">'+list.map((s,i)=>`<div class="line"><div class="body">
    <strong>${i+1}. ${esc(s.title)}</strong></div>${btn('activate','切换','',`data-session="${s.pid}:${s.hwnd}"`)}</div>`).join('')+'</div>':
    '<p>当前没有可切换的 MSTSC 窗口。</p>';
  if($('sessions').dataset.last!==html){$('sessions').dataset.last=html;$('sessions').innerHTML=html;}
}
function editProfile(index){
  const p=profiles.connections[index];
  editor(p?'编辑连接':'新建连接',
    field('连接名','name',p?.name,'required maxlength="80"')+
    `<div class="two">${field('主机名 / IP','host',p?.host,'required')+field('端口','port',p?.port||3389,'type="number" min="1" max="65535" required')}</div>`+
    field('用户名（可选）','username',p?.username,'maxlength="256"')+
    `<div class="choices">${toggle('全屏',p?.fullscreen,'name="fullscreen"',true)+toggle('多屏',p?.multimon,'name="multimon"',true)+toggle('管理会话 /admin',p?.admin,'name="admin"',true)}</div>
    <p>连接资料仅保存在当前账户的 DPAPI 加密库。密码在 Windows 窗口输入。</p>`+
    (p?btn('remove-profile','删除连接','danger'):''),
    async f=>{
      const list=copy(profiles.connections);
      const v={name:f.get('name').trim(),host:f.get('host').trim(),port:Number(f.get('port')),
        username:f.get('username').trim(),fullscreen:f.has('fullscreen'),multimon:f.has('multimon'),admin:f.has('admin')};
      if(p)list[index]=v;else list.push(v);
      await saveProfiles(list);
    });
  $('fields').onclick=e=>{
    if(e.target.dataset.do==='remove-profile') confirmAction('删除连接',`从当前加密库移除“${p.name}”，不删除 Windows 已保存的凭据。`,
        ()=>saveProfiles(profiles.connections.filter((_,i)=>i!==index)),'删除');
  };
}
async function remoteAction(op,b){
  const i=+b.closest('[data-index]')?.dataset.index;
  if(['next','previous','host'].includes(op))return api('action',op);
  if(op==='activate')return remote(b.dataset.session);
  if(op==='connect')return remote('connect',profiles.connections[i].name);
  if(op==='new-remote')return editProfile();
  if(op==='edit-remote')return editProfile(i);
  if(op==='export-vault'){if(await choose(op)) toast('已导出加密连接库');return;}
  if(op==='import-vault'){
    const p=await choose(op);
    if(!p)return;
    const names=new Set(profiles.connections.map(p=>p.name.trim().toLowerCase()));
    const add=p.connections.filter(v=>!names.has(v.name.trim().toLowerCase()));
    confirmAction('追加远程连接',`将导入 ${add.length} 条，跳过 ${p.connections.length-add.length} 条同名项。旧密码、脚本及额外命令行参数不会迁移。`,
      ()=>saveProfiles([...profiles.connections,...add]),'追加');
  }
}
const wheel=(action,value=null)=>api('wheel',{action,value});
let wheelEpoch=0;
function drawWheel(){
  setHeaders(btn('scan','重新扫描')+btn('tune','调校')+btn('fix','检查并修复','primary'));
  $('page').innerHTML=`<div class="stack">
    <div class="hero"><div class="title"><h2 id="wheel-state">正在检测接收器…</h2>${glyph('wheel')}</div>
      <p id="wheel-message"></p><div class="row" id="wheel-policy"></div></div>
    <div class="card"><h2>正常滚轮基准</h2><p>先确认滚动正常，再选设备采集。每次采集后回到只读，进入调校才能开启写入。</p>
      <div id="receivers"></div></div>
    <div class="card"><h2>检测与恢复</h2><p id="wheel-detail"></p>
      <span class="hint">仅 Logitech HID++ 0x2121 · 单接收器 · USB 通知与轮询兜底</span></div>
    </div>`;
}
function updateWheel(v){
  if(!v||!$('wheel-state'))return;
  const c=v.config,m=v.summary||{};
  const phase={Initializing:'正在初始化',Online:'设备在线',Offline:'等待设备回连',Repairing:'正在恢复',RetryWait:'等待重试',Degraded:'设备异常',Paused:'已暂停'};
  $('wheel-state').textContent=c?(phase[m.phase]||'等待设备'):'尚未绑定';
  $('wheel-message').textContent=v.message||'正在读取设备状态';
  $('wheel-detail').textContent=`已修复 ${m.repairs||0} 次 · 写入失败 ${m.errors||0} 次 · 当前模式 ${m.current??'未知'} · ${m.detection||'初始化中'}`;
  const policy=c?`<span class="badge ${c.dry_run?'':'on'}">${c.dry_run?'只读':'允许写入'} · 基准 ${c.baseline_mode}</span>`+
    btn('pause',c.auto_repair_enabled?'暂停自动修复':'恢复自动修复')+btn('recapture','重新采集'):'';
  if($('wheel-policy').dataset.last!==policy){$('wheel-policy').innerHTML=policy;$('wheel-policy').dataset.last=policy;}
  if(wheelEpoch!==v.generation||!$('receivers').innerHTML) {
    wheelEpoch=v.generation;
    $('receivers').innerHTML=v.devices.length?v.devices.map((d,i)=>
      `<div class="line"><div class="body">${esc(d)}</div>${btn('capture','采集','',`data-index="${i}"`)}</div>`).join(''):
      '<span class="hint">未列出新设备时，请确认已连接且原 Logi+ 已退出，再点重新扫描。</span>';
  }
  document.querySelectorAll('[data-do="tune"],[data-do="fix"]').forEach(b=>b.disabled=!c);
}
function tune(c){
  if(!c) return toast('请先选择设备并采集基准');
  const knobs=[['poll_ms','在线轮询',250,60000],['offline_poll_ms','离线探测',250,60000],
    ['timeout_ms','响应超时',50,5000],['settle_ms','回连稳定等待',0,5000],
    ['fast_retry_budget_ms','快速重试预算',100,10000],['event_probe_timeout_ms','事件探测超时',50,1000]];
  const flags=[['auto_repair_enabled','自动修复'],['force_on_reconnect','回连时强制恢复'],['usb_event_enabled','USB 事件'],['hidpp_event_enabled','HID++ 无线通知']];
  editor('滚轮调校',
    toggle('允许向所选设备写入滚轮设置',!c.dry_run,'name="write"')+
    '<p>关闭即为只读，手动修复也不会写入。开启无线通知可能设置接收器通知位，不改变系统滚动选项。</p>'+
    `<div class="two"><label class="field">分辨率<select name="resolution">${options(['captured','high','low'],c.resolution)}</select></label>
    <label class="field">检测方式<select name="detection_mode">${options(['hybrid','polling'],c.detection_mode)}</select></label></div>
    <p>captured 沿用采集值，high / low 使用高低分辨率。hybrid 并用事件和轮询。</p>
    <div class="choices">${flags.map(([k,t])=>toggle(t,c[k],`name="${k}"`,true)).join('')}</div>
    <p>时间单位：毫秒</p><div class="two">${knobs.map(([k,t,a,b])=>field(t,k,c[k],`type="number" required min="${a}" max="${b}"`)).join('')}</div>`,
    async f=>{
      const patch={dry_run:!f.has('write'),resolution:f.get('resolution'),detection_mode:f.get('detection_mode')};
      for(const [k] of flags) patch[k]=f.has(k);
      for(const [k] of knobs) patch[k]=Number(f.get(k));
      await wheel('save',patch);
    });
}
async function wheelAction(op,b){
  if(op==='tune')return tune(status.wheel?.config);
  if(['capture','recapture'].includes(op)){
    const generation=wheelEpoch,index=Number(b.dataset.index||0);
    confirmAction('确认正常滚轮状态', '请仅在滚动方向和速度正常时继续。采集会替换旧基准，并重置为只读。',()=>wheel(op,{generation,index}),'采集');
  } else if(['fix','scan','pause'].includes(op)){
    await wheel(op);
    toast('指令已交给设备线程，请查看实时状态');
  }
}
