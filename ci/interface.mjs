import assert from 'node:assert/strict';
import { mkdir } from 'node:fs/promises';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { webkit, chromium } from 'playwright';

// This covers the actual shipped HTML, routing, form controls and keyboard capture.
// Device and login boundaries deliberately use a fake typed IPC response in browsers.
function install(windows) {
  const modules = Object.fromEntries(['launcher','power','remote','wheel'].map(name=>[
    name,{enabled:name==='launcher',login:false}
  ]));
  const state={
    windows, tray:true, revision:0, registered:0, login:false, expected:false, backup:false, keys:{},
    prefs:{version:1,modules,keys:{},glass:false,floating:false,plan:{display:false,periods:[]},
      library:{items:[],groups:['常用'],locked:false,compact:false}}
  };
  const listeners={};
  window.bridge={state,events:[],listeners};
  window.__TAURI__={
    event:{listen:async(k,cb)=>{listeners[k]=cb;}},
    core:{invoke:async(cmd,{op,data})=>{
      window.bridge.events.push({cmd,op,data});
      if(cmd==='choose'&&op==='catalog')return [{name:'Demo',target:'https://example.invalid/demo'}];
      if(cmd!=='request') throw Error('Unexpected file request');
      if(op==='save'){
        if(state.revision!==data.revision) throw Error('Stale write');
        state.prefs=data.prefs;
        state.login=state.expected=Object.values(data.prefs.modules).some(m=>m.login);
        state.registered=Object.keys(data.prefs.keys).length;
        state.revision++;
        state.backup=true;
        for(const i of data.prefs.library.items)state.keys[i.id]=['gongju','gj'];
      }
      if(op==='save'||op==='state')return JSON.parse(JSON.stringify(state));
      if(op==='id')return '3b0b5625-9952-43e8-a30c-7be6f685626'+state.prefs.library.items.length;
      if(op==='launch')return null;
      if(op==='monitor')return {revision:state.revision,power:'已启动',sessions:[{pid:7,hwnd:123,title:'Local demo'}],
        wheel:{config:null,devices:['Test HID++'],generation:1,summary:{},message:'模拟设备'}};
      if(op==='remote'&&data.action==='list')return {connections:[]};
      throw Error('Unexpected command: '+op);
    }}
  };
}

await mkdir('captures',{recursive:true});
for(const [name, engine, windows] of [['chromium',chromium,true],['webkit',webkit,false]]){
  const browser=await engine.launch();
  const page=await browser.newPage({viewport:{width:1010,height:704}});
  page.setDefaultTimeout(5500);
  const errors=[];
  page.on('pageerror',e=>errors.push(e.message));
  try{
    await page.addInitScript(install,windows);
    await page.goto(pathToFileURL(resolve('web/index.html')).href);
    const go=key=>page.locator('nav [data-page="'+key+'"]').click();
    const action=key=>page.locator('[data-do="'+key+'"]').first().click();
    const checkTiles=async count=>{
      await page.locator('#modal').waitFor({state:'hidden'});
      const handles=page.locator('#items [data-drag]');
      assert.equal(await handles.count(),count);
      assert.equal(await handles.evaluateAll(all=>all.every(el=>typeof el.onpointerdown==='function')),true);
    };
    await page.locator('.deck .card').first().waitFor();
    assert.equal(await page.locator('.deck .card').count(),4);
    assert.equal(await page.locator('#status-wheel').innerText(),windows?'未启用':'仅 Windows');
    await page.screenshot({path:'captures/'+name+'-flat.png'});
    const module=(k,field)=>page.locator('[data-module="'+k+'"][data-field="'+field+'"]');
    await module('power','enabled').click();
    await module('power','login').click();
    assert.deepEqual(await page.evaluate(()=>Object.values(bridge.state.prefs.modules).map(m=>m.login)),
      [false,true,false,false]);
    await module('power','enabled').click();
    assert.equal(await page.evaluate(()=>bridge.state.login),false);
    await go('launcher');
    assert.equal(await page.locator('#query').evaluate(el=>document.activeElement===el),true);
    await action('catalog');
    await page.locator('[name="ids"]').first().check();
    await page.locator('#submit').click();
    await page.locator('.tile').waitFor();
    await checkTiles(1);
    await action('add');
    await page.locator('[name="name"]').fill('工具 <img src=x>');
    await page.locator('#target').fill('https://example.invalid/');
    await page.locator('#submit').click();
    await page.locator('.tile').nth(1).waitFor();
    await checkTiles(2);
    assert.equal(await page.locator('.tile img').count(),0);
    await page.locator('#query').fill('gj');
    await page.locator('#query').press('Enter');
    await page.waitForFunction(()=>bridge.events.some(e=>e.op==='launch'));
    await page.locator('#query').fill('');
    await action('library');
    await action('organize');
    await action('select-all');
    assert.equal(await page.locator('[name="ids"]:checked').count(),2);
    await page.locator('#cancel').click();
    await action('lock');
    await checkTiles(0);
    assert.equal(await page.locator('[data-do="add"]').isDisabled(),true);
    await go('settings');
    await page.locator('#glass').click();
    await page.locator('body.glass').waitFor();
    await page.locator('[data-bind="home"]').press('Control+Alt+K');
    await action('save-keys');
    assert.equal(await page.evaluate(()=>bridge.state.prefs.keys.home),'Ctrl+Alt+K');
    await page.screenshot({path:'captures/'+name+'-glass.png'});
    await go('remote');
    if(windows){
      await action('enable');
      await page.locator('[data-session="7:123"]').waitFor();
      await go('wheel');
      await action('enable');
      await page.locator('[data-do="capture"]').waitFor();
      assert.equal(await page.locator('[data-do="fix"]').isDisabled(),true);
    }else{
      assert.equal(await page.locator('[data-do="enable"]').count(),0);
      assert.match(await page.locator('#page').innerText(),/Windows/);
    }
    await page.setViewportSize({width:710,height:520});
    await go('home');
    await page.locator('.deck').waitFor();
    assert.equal(await page.evaluate(()=>document.querySelector('#content').scrollWidth<=document.querySelector('#content').clientWidth+1),true);
    await page.screenshot({path:'captures/'+name+'-narrow.png'});
    assert.deepEqual(errors,[]);
    console.log(name+': shell navigation, login isolation, launcher, escaping, shortcuts, platform gating and layout passed');
  }catch(e){
    console.error(name,errors,await page.locator('body').innerText());
    await page.screenshot({path:'captures/'+name+'-failure.png'});
    throw e;
  }finally { await browser.close(); }
}
