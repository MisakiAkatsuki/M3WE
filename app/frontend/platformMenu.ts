import {isMac,shortcutName} from './platform'
import {useLayoutEffect,useRef,useState} from 'react'
import {invoke} from '@tauri-apps/api/core'
import {listen} from '@tauri-apps/api/event'
import {error,panelLabel} from './store'
import type {Entry,MenuItem} from './widgets'

// Japanese captions follow Windows' access-key convention. In English use
// the matching letter in the word. The top-level order is fixed across modes.
const access=['F','E','V','S','M','R','A','P','Y','X','H']
const escape=(name:string)=>name.replaceAll('&','&&').replace(/[\t\n\r]/g,' ')
function heading(name:string,i:number,english:boolean){
  if(isMac)return escape(name)
  const key=access[i],label=escape(name)
  const pos=label.toUpperCase().indexOf(key)
  return english&&pos>=0?label.slice(0,pos)+'&'+label.slice(pos):label+'(&'+key+')'
}

export function usePlatformMenu(menus:[string,MenuItem[]][],english:boolean,blocked:boolean,onAction:()=>void){
  const [fallback,setFallback]=useState(false)
  const latest=useRef({actions:new Map<string,Entry>(),encoded:'',onAction})
  const actions=new Map<string,Entry>()
  const encoded=JSON.stringify(menus.map(([name,items],g)=>({
    title:heading(name,g,english),
    rows:items.map((item,i)=>{
      if(typeof item==='string')return escape(item)
      const enabled=!item.disabled&&!blocked
      if(enabled)actions.set('m3we-'+g+'-'+i,item)
      const application=isMac&&!!item.application
      const key=item.shortcut&&!application?(isMac?'    ':'\t')+shortcutName(item.shortcut):''
      return {text:escape(item.label)+key,enabled,checked:item.checked??null,application}
    })
  })))
  useLayoutEffect(()=>{latest.current={actions,encoded,onAction}})
  useLayoutEffect(()=>{
    if(panelLabel!=='main')return
    let active=true
    const started=listen<string>('menu-action',event=>{
      if(!active)return
      const v=latest.current
      const item=v.actions.get(event.payload)
      if(!item)return
      v.onAction()
      void Promise.resolve(item.run()).catch(error).finally(()=>{
        // The OS toggles a checked menu item before dispatch, including radio
        // buttons already selected and actions that can be cancelled.
        if(active&&item.checked!==undefined)refresh(latest.current.encoded,true)
      })
    })
    return ()=>{active=false;void started.then(unlisten=>unlisten())}
  },[])
  function refresh(value:string,recheck=false){
    void invoke('sync_menu',{groups:JSON.parse(value),recheck})
      .then(()=>setFallback(false)).catch(e=>{error(e);setFallback(true)})
  }
  useLayoutEffect(()=>{
    if(panelLabel==='main')refresh(encoded)
  },[encoded])
  return fallback
}
