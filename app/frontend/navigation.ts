import {isMac} from './platform'
import {clock,send,t,equal,navigate,clamp} from './store'
import type {Workspace} from './store'
import {openTime,timeOp} from './TimeTools'
import type {Entry} from './widgets'
import {pose} from './Handles'
import type {Mode} from './Timeline'

// Each chord has one owner. The menu, the searchable list and the dispatcher
// use these same entries, including disabled items and alternate layouts.
export function navigationEntries(s:Workspace,mode:Mode,search:()=>void,change:(m:Mode)=>void){
  const doc=t('作品','Projects'),time=t('時間移動','Navigation'),keys=t('キー','Keys')
  const view=t('操作ビュー','Work view'),timeline=t('タイムライン','Timeline')
  const list:Entry[]=[]
  function add(group:string,shortcut:string,label:string,run:Entry['run'],disabled=false){
    list.push({group,shortcut,label,run,disabled})
  }
  const mm=s.prefs.mmdKeys
  const editing=mode==='graph'||mode==='list'
  const noCamera=!!s.dialogue||s.project.active===0
  const noActor=!s.actors.length||noCamera
  const bones=s.rows.filter(r=>r.kind==='bone')
  const noSkeleton=noActor||!s.actors[s.actor]?.bones||s.actors[s.actor].accessory
  const current=s.tabs.findIndex(tab=>tab.id===s.tab)
  const go=(frame:number)=>send('seek',{frame:clamp(Math.floor(frame),0,s.end)})
  const markers=Object.keys(s.markers).map(Number).sort((a,b)=>a-b)
  const step=(direction:number)=>{
    const now=clock.get().at
    const f=direction>0?markers.find(f=>f>now):[...markers].reverse().find(f=>f<now)
    if(f!==undefined)return go(f)
  }
  const chooseBone=(dir:number)=>{
    const index=bones.findIndex(b=>equal(b.target,s.target))
    const next=bones[clamp(index<0?0:index+dir,0,bones.length-1)]
    if(next)void send('choose',{target:next.target})
  }
  add(doc,'Ctrl+P',t('コマンド検索','Command search'),search)
  add(doc,'Ctrl+Tab',t('次の作品','Next project'),()=>send('tab',{id:s.tabs[(current+1)%s.tabs.length].id}),s.tabs.length<2)
  add(doc,'Ctrl+Shift+Tab',t('前の作品','Previous project'),()=>send('tab',{id:s.tabs[(current+s.tabs.length-1)%s.tabs.length].id}),s.tabs.length<2)
  for(const dir of [-1,1]){
    const prev=dir<0,h=prev?'ArrowLeft':'ArrowRight',v=prev?'ArrowUp':'ArrowDown'
    const prevNext=(a:string,b:string,c:string,d:string)=>prev?t(a,c):t(b,d)
    add(time,h,prevNext('1フレーム戻る','1フレーム進む','Previous frame','Next frame'),()=>go(clock.get().at+dir))
    add(time,'Shift+'+h,prevNext('10フレーム戻る','10フレーム進む','Back 10 frames','Forward 10 frames'),()=>go(clock.get().at+dir*10))
    add(time,'Ctrl+'+h,s.project.active===0?prevNext('前のカットへ','次のカットへ','Previous cut','Next cut'):prevNext('前のキーへ','次のキーへ','Previous key','Next key'),()=>send('jump',{forward:!prev}))
    add(time,'Ctrl+'+v,prevNext('前のマーカーへ','次のマーカーへ','Previous marker','Next marker'),()=>step(dir),!markers.length)
    add(keys,v,prevNext('前のボーン','次のボーン','Previous bone','Next bone'),()=>chooseBone(dir),!editing||!bones.length)
    add(keys,prev?',':'.',prevNext('前のチャンネル','次のチャンネル','Previous channel','Next channel'),
      ()=>send('choose',{target:s.target,axis:(s.axis+dir+s.labels.length)%s.labels.length}),!editing||s.labels.length<2)
    add(keys,'Shift+Alt+'+h,prevNext('キーを10フレーム前へ','キーを10フレーム後へ','Move keys back 10 frames','Move keys forward 10 frames'),()=>timeOp('nudge',{by:dir*10}),!editing||!s.time.span)
    add(time,prev?'[':mm?'Shift+]':']',prevNext('再生開始を現在位置に','再生終了を現在位置に','Set in at playhead','Set out at playhead'),()=>timeOp('edge',{start:prev}))
  }
  add(time,'Ctrl+Shift+G',t('現在のフレームを記憶','Remember playhead position'),()=>send('remember'))
  add(time,'Ctrl+G',t('記憶した位置に移動','Go to remembered frame')+'  '+s.savedFrame+' F',()=>go(s.savedFrame))
  add(time,'Ctrl+Home',t('作品の先頭へ','Project start'),()=>go(0))
  add(time,'Ctrl+End',t('作品の末尾へ','Project end'),()=>go(s.end))
  add(timeline,'-',t('時間軸を縮小','Zoom out'),()=>navigate('out'))
  add(timeline,'=',t('時間軸を拡大','Zoom in'),()=>navigate('in'))
  add(timeline,'/',t('選択軸だけ表示','Isolate channel'),()=>navigate('axis'),!editing)
  add(timeline,'F3',t('キー一覧とグラフを切り替え','Toggle keys and graph'),()=>change(mode==='graph'?'list':'graph'),!editing)
  add(view,'A',s.handles.controls?t('操作用ボーンを全選択','Select all control bones'):t('全ボーンを選択','Select all bones'),()=>pose('select',{mode:s.handles.controls?'controls':'all'}),noSkeleton)
  add(view,mm?'Z':'G',t('移動ツール','Move tool'),()=>pose('tool',{translate:true}),noCamera)
  add(view,mm?'X':'R',t('回転ツール','Rotate tool'),()=>pose('tool',{translate:false}),noCamera)
  add(view,'L',t('座標系を切り替え','Switch coordinate space'),()=>pose('tool',{global:!s.handles.global}),noCamera)
  add(view,'0',t('操作ビューと出力カメラを切り替え','Toggle work and output views'),()=>send('camera',{output:!s.camera}),noCamera)
  add(view,'1',t('正面から見る','Front view'),()=>send('view',{side:5}),noCamera)
  add(view,mm?'C':'Shift+B',t('ボーン選択を切り替え','Toggle bone picking'),()=>pose('tool',{bones:!s.handles.bones}),noSkeleton)
  if(mm){
    add(keys,'S',t('未登録のボーンを選択','Select pending bones'),()=>pose('select',{mode:'draft'},s.tab),noActor||!s.handles.drafts)
    add(keys,'F',t('選択した行に貼り付け…','Paste to active track…'),()=>openTime('paste:active'),!editing||!s.flags.paste)
    for(const [bind,scope,insert] of [['I','primary',true],['K','primary',false],['U','secondary',true],['J','secondary',false]] as const){
      const name=scope==='primary'?(s.time.stage?t('カメラ','Camera'):t('ボーン','Bones')):(s.time.stage?t('ライト','Light'):t('モーフ','Morphs'))
      add(keys,bind,name+(insert?t('のフレーム列を挿入…',' • Insert frames…'):t('のフレーム列を削除…',' • Remove frames…')),
        ()=>openTime('columns:'+scope+(insert?'-insert':'-delete')),!editing)
    }
  }else{
    add(keys,'I',t('フレーム列を挿入…','Insert frames…'),()=>openTime('columns'),!editing)
    add(keys,'Shift+I',t('フレーム列を削除…','Remove frames…'),()=>openTime('columns:default-delete'),!editing)
  }
  return list
}

export function keysFor(s:Workspace,menus:Entry[],extra:Entry[]){
  const entries=[...menus,...extra]
  const map=new Map<string,Entry>()
  for(const item of entries)if(item.shortcut)map.set(item.shortcut,item)
  const alias=(key:string,target:string)=>{
    const item=map.get(target)
    if(item)map.set(key,item)
  }
  alias('Ctrl+Shift+Z','Ctrl+Y')
  alias('Ctrl+Shift+P','Ctrl+P')
  alias('Ctrl+R','Ctrl+M')
  // Spotlight owns Command-Space. Keep the existing binding available as an alias.
  if(isMac)alias('Shift+T','Ctrl+Space')
  alias('Backspace','Delete')
  alias('Shift+F',s.prefs.mmdKeys?'Shift+F':'F')
  alias('Shift+=','=')
  if(s.prefs.mmdKeys){
    alias('P','Space');alias('G','Ctrl+G')
  }else{
    alias('C','0');alias('S','Enter')
  }
  return map
}

export function chord(e:KeyboardEvent){
  let k=e.key.length===1?e.key.toUpperCase():e.key
  // Option can turn the S in Save All into a layout-specific symbol (e.g. ß).
  if(isMac&&e.metaKey&&e.altKey&&e.code==='KeyS'&&!/^[a-z]$/i.test(e.key))k='S'
  if(k===' ')k='Space'
  if(k==='}'||k==='む')k=']'
  if(k==='+')k='='
  return (e.ctrlKey||e.metaKey?'Ctrl+':'')+(e.shiftKey?'Shift+':'')+(e.altKey?'Alt+':'')+k
}
