import {useEffect,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {Btn} from './widgets'
import {Dialog} from './Panel'
import {error,pane,send,t} from './store'
import type {Workspace} from './store'

export function accessName(grant:Workspace['access']){
  return grant==='edit'?t('参照と編集','Read and edit'):grant==='read'?t('参照のみ','Read only'):t('停止中','Off')
}
export function useAccess(grant:Workspace['access'],panel:boolean){
  useEffect(()=>{
    if(grant!=='edit')return
    let last=false
    const pointers=new Set<number>()
    function update(){
      const el=document.activeElement
      const busy=panel||pointers.size>0||!!document.querySelector('.popup,dialog[open]')||
        !!el?.matches('input:not([type=checkbox]):not([type=radio]),textarea,select,[contenteditable=true]')
      if(last!==busy){last=busy;void invoke('editing',{busy})}
    }
    const down=(e:PointerEvent)=>{pointers.add(e.pointerId);update()}
    const up=(e:PointerEvent)=>{pointers.delete(e.pointerId);queueMicrotask(update)}
    const blur=()=>{pointers.clear();update()}
    const change=()=>queueMicrotask(update)
    // User editing takes precedence, including detached panels and IME input.
    addEventListener('focusin',update,true);addEventListener('focusout',change,true)
    addEventListener('pointerdown',down,true);addEventListener('pointerup',up,true)
    addEventListener('pointercancel',up,true);addEventListener('blur',blur)
    addEventListener('keyup',change)
    update()
    return ()=>{
      removeEventListener('focusin',update,true);removeEventListener('focusout',change,true)
      removeEventListener('pointerdown',down,true);removeEventListener('pointerup',up,true)
      removeEventListener('pointercancel',up,true);removeEventListener('blur',blur)
      removeEventListener('keyup',change)
      if(last)void invoke('editing',{busy:false})
    }
  },[grant,panel])
}

type Destinations={active:string|null,defaultPath:string|null,picked:string|null}
function destinations(tab:string,pick:boolean){
  return invoke<Destinations|null>('perform',{tab,action:{op:'accessLocation',pick}})
}

export function AccessPanel({s}:{s:Workspace}){
  const [choice,select]=useState<'read'|'edit'>(s.access==='edit'?'edit':'read')
  const [render,setRender]=useState(s.renderAllowed)
  const [busy,wait]=useState(false)
  const [command,setCommand]=useState('')
  const [places,setPlaces]=useState<Destinations|null>(null)
  const [directory,setDirectory]=useState<string|null>(null)
  useEffect(()=>{
    let alive=true
    void invoke<string>('mcp_command').then(setCommand).catch(error)
    void destinations(s.tab,false).then(paths=>{
      if(!alive||!paths)return
      setPlaces(paths)
      setDirectory(paths.active??paths.defaultPath)
    }).catch(error)
    return ()=>{alive=false}
  },[s.tab])
  async function choose(){
    if(busy)return
    wait(true)
    try{
      const next=await destinations(s.tab,true)
      if(next?.picked)setDirectory(next.picked)
    }catch(e){error(e)}
    finally{wait(false)}
  }
  const exporting=choice==='edit'&&render
  const unchanged=s.access===choice&&s.renderAllowed===exporting&&(!exporting||directory===places?.active)
  const label=choice==='read'?t('参照のみ許可','Allow read only'):
    !render?s.access==='edit'?t('書き出しを停止','Revoke export access'):t('参照と編集を許可','Allow read and edit'):
    s.renderAllowed?t('保存先を適用','Apply folder'):t('編集と書き出しを許可','Allow editing and exports')
  async function change(grant:Workspace['access']){
    if(busy)return
    wait(true)
    const allow=grant==='edit'&&render
    if(await send('access',{grant,confirmed:grant!=='off',render:allow,directory:allow?directory:null})){
      if(grant==='off')select('read')
      pane.set(null)
    }
    wait(false)
  }
  return <Dialog title={t('AI連携（MCP）','AI connection (MCP)')} width={500}>
    <div className="strip">
      <b>{accessName(s.access)}</b><span className="spring"/>
      {s.access!=='off'&&<button disabled={busy} onClick={()=>change('off')}>{t('接続を停止','Stop access')}</button>}
    </div>
    <p>{t('このユーザーと同じ権限で動く、同じパソコン上のアプリが、開いているすべての作品にアクセスできます。M3WEを終了すると接続は解除されます。','Apps on this computer running under your account with the same privileges can access all open projects. Access ends when you quit M3WE.')}</p>
    <section>
      <label><input type="radio" name="access" checked={choice==='read'} onChange={()=>select('read')}/><strong>{accessName('read')}</strong></label>
      <p>{t('接続したアプリは、作品名、トラック、キー、セリフ、読み込み済みのプリセット一覧、プレビュー画像を取得できます。','Connected apps can read project names, tracks, keys, dialogue, loaded preset names and previews.')}</p>
      <label><input type="radio" name="access" checked={choice==='edit'} onChange={()=>select('edit')}/><strong>{accessName('edit')}</strong></label>
      <p>{t('タブの切り替え、再生、シーン、動き、表情、カメラ、ライト、物理演算、合成の編集も許可します。取り消せるのはこの接続での編集だけです。作品の保存は手動で行います。','Apps can also switch tabs, control playback and edit scenes, motion, expressions, cameras, lights, physics and compositing. They can only undo edits made during this grant. Save projects manually.')}</p>
      {choice==='edit'&&<>
        <label><input type="checkbox" checked={render} onChange={e=>setRender(e.target.checked)}/>{t('画像・動画の書き出しも許可','Allow image and video exports')}</label>
        {render&&<>
          <div className="strip">
            <strong>{t('書き出し先','Export folder')}</strong><span className="spring"/>
            {places?.defaultPath&&directory!==places.defaultPath&&
              <button disabled={busy} onClick={()=>setDirectory(places.defaultPath)}>{t('既定に戻す','Use default')}</button>}
            <button disabled={busy||!places} onClick={()=>void choose()}>{t('変更…','Change…')}</button>
          </div>
          <code style={{userSelect:'text',display:'block',overflowWrap:'anywhere'}}>{directory??(places?t('保存先を選んでください。','Choose a folder.'):'')}</code>
          <p>{t('毎回新しい名前で保存します。完了やエラーは接続したアプリに通知します。','Each export uses a new name. The connected app can check the result and any errors.')}</p>
        </>}
      </>}
    </section>
    <section>
      <strong>{t('接続コマンド','Client command')}</strong>
      <code style={{userSelect:'text',display:'block',whiteSpace:'pre-wrap',overflowWrap:'anywhere'}}>{command}</code>
      <p>{t('接続先のアプリによっては、取得した内容を外部サービスへ送る場合があります。信頼できるアプリだけを使用してください。','A client may send project data to an external service. Only use clients you trust.')}</p>
      <div className="strip">
        <span className="spring"/><button onClick={()=>pane.set(null)}>{t('閉じる','Close')}</button>
        <Btn tip={label} className="prominent" disabled={busy||unchanged||(exporting&&!directory)} onClick={()=>change(choice)}>
          {label}
        </Btn>
      </div>
    </section>
  </Dialog>
}
