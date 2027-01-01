// Only loaded by the isolated, debug-only editor check with M3WE_CHECK_FX.
void (async()=>{
  const {invoke}=window.__TAURI_INTERNALS__
  const finish=payload=>invoke('plugin:event|emit',{event:'editor-check-finished',payload})
  const state=()=>invoke('perform',{tab:null,basis:null,action:{op:'state'}})
  const get=selector=>document.querySelector(selector)
  const sleep=ms=>new Promise(resolve=>setTimeout(resolve,ms))
  const wait=async(name,read)=>{
    const end=performance.now()+40000
    do {
      // Global export success notices can also be hosted in the open dialog.
      const err=get('#fx-editor .fx-error[role=alert]')
      if(err)throw Error(name+' / '+err.textContent)
      const node=await read()
      if(node)return node
      await sleep(70)
    }while(performance.now()<end)
    throw Error(name)
  }
  const set=async(el,value)=>{
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el),'value').set.call(el,String(value))
    el.dispatchEvent(new Event(el.tagName==='SELECT'?'change':'input',{bubbles:true}))
    await sleep(65)
  }
  try{
    await wait('load scene',async()=>get('.timeline')&&(await state()).actors.length===2)
    const original=await state()
    document.body.dispatchEvent(new KeyboardEvent('keydown',{key:'p',bubbles:true,ctrlKey:!/Mac/.test(navigator.platform),metaKey:/Mac/.test(navigator.platform)}))
    await set(await wait('command search',()=>get('.palette input[aria-controls=commands]')),'MME')
    const command=await wait('FX command',()=>[...document.querySelectorAll('#commands button')].find(el=>!el.disabled&&el.textContent.includes('MME')))
    command.click()
    const dialog=await wait('FX dialog',()=>get('#fx-editor:modal'))
    const action=(op,args={})=>invoke('perform',{tab:null,basis:null,action:{op,...args}})
    const check=(test,msg)=>{if(!test)throw Error(msg)}
    if(original.sceneFx){
      check(!original.fxLive&&!get('#fx-trust').checked&&get('#fx-apply').disabled,'Reopening ran the effect')
      check(get('#fx-file').value===original.sceneFx.file&&get('#fx-params').value==='Mix=0.9','Restored effect')
      check(original.sceneFx.after?.length===1&&original.sceneFx.after[0].file.endsWith('mme-dual.fx'),'Restored second layer')
      await wait('AE selection restored',()=>get('#fx-link').checked)
      get('#fx-trust').click()
      ;(await wait('reapply',()=>get('#fx-apply:enabled'))).click()
      await wait('reactivate',async()=>!get('#fx-editor')&&(await state()).fxLive)
      const reloaded=await state()
      check(original.revision===reloaded.revision&&!reloaded.flags.undo,'Reapply changed history')
      if (original.fxEngine==='windows') {
        const {directory,aviLimit,mipmaps}=reloaded.output
        const name='Fx-UI.mp4'
        check(directory && original.sceneFx.file.replaceAll('/','\\')===directory.replaceAll('/','\\')+'\\mme-sweep.fx','Dedicated test destination')
        const settings={width:640,height:360,fps:30,scale:1,mode:'movie',format:'mp4',
          start:27,end:34,aeScene:false,bitrate:18,aviLimit,mipmaps,mattes:[],
          audio:false,transparent:false,simulate:true,background:false,destination:{directory,name}}
        const plan=await action('renderTarget',{settings})
        check(!plan.error && !plan.folder,plan.error || 'Movie destination')
        await action('render',{settings,preview:false})
        await wait('regular MP4',async()=>{
          const out=(await state()).output
          return !out.active && out.result?.path?.endsWith(name)
        })
      }
      get('#fx-live').click()
      ;(await wait('can remove',()=>get('#fx-remove'))).click()
      await wait('removed',async()=>!get('#fx-editor')&&!(await state()).sceneFx)
      const linked=await invoke('edit_fx',{tab:original.tab,request:{op:'link-status'}})
      check(!linked,'AE selection retained')
      const restored=await action('undo')
      check(restored.fxLive&&restored.sceneFx.file===original.sceneFx.file,'Undo remove')
      await finish({reopened:true,rev:original.revision,frame:original.tick.at,removed:true,undo:true})
      return
    }
    get('#fx-file').nextElementSibling.click()
    await wait('file picked',()=>get('#fx-file').value.endsWith('mme-sweep.fx'))
    if(!get('#fx-preview').disabled)throw Error('Trust required')
    await set(get('#fx-frame'),30)
    await set(get('#fx-first'),29)
    await set(get('#fx-last'),31)
    const pictures=[]
    const ready=()=>get('.fx-display img')?.naturalWidth===640&&!get('#fx-before').disabled
    if(original.fxEngine==='windows')check(get('#fx-engine').value==='portable','Bundled Slang by default')
    for(const engine of original.fxEngine==='windows'?['native','portable']:['metal']){
      if(engine!=='metal')await set(get('#fx-engine'),engine)
      if(!get('#fx-trust').checked)get('#fx-trust').click()
      ;(await wait('enabled',()=>get('#fx-preview:enabled'))).click()
      await wait('preview '+engine,()=>ready()&&get('#fx-after[aria-pressed=true]'))
      const src=get('.fx-display img').src
      get('#fx-before').click()
      await wait('before',()=>ready()&&get('.fx-display img').src!==src)
      get('#fx-after').click()
      await wait('after',()=>ready()&&get('.fx-display img').src===src)
      pictures.push([engine,src.length])
    }
    const r=dialog.getBoundingClientRect()
    if(r.x<0||r.right>innerWidth+1||r.bottom>innerHeight+1||dialog.scrollWidth>dialog.clientWidth+1)throw Error('Dialog overflow')
    await set(get('#fx-params'),'Mix=0.9')
    const filename=get('#fx-file').value.replace('mme-sweep.fx','mme-dual.fx')
    get('#fx-add').click()
    await wait('second layer',()=>get('#fx-file').value===''&&get('#fx-preview').disabled)
    await set(get('#fx-file'),filename)
    get('#fx-up').click()
    await wait('move up',()=>get('#fx-up').disabled&&get('#fx-file').value===filename)
    get('#fx-down').click()
    await wait('move down',()=>get('#fx-down').disabled&&get('#fx-file').value===filename)
    get('#fx-delete').click()
    await wait('delete layer',()=>get('#fx-file').value.endsWith('mme-sweep.fx')&&get('#fx-params').value==='Mix=0.9')
    get('#fx-add').click()
    await wait('add again',()=>get('#fx-file').value==='')
    await set(get('#fx-file'),filename)
    check(!get('#fx-trust').checked&&!get('#fx-link').checked,'Layers require review')
    if(original.fxEngine==='windows')check(get('#fx-engine').disabled&&get('#fx-engine').value==='portable','Portable stack')
    get('#fx-link').click()
    get('#fx-trust').click()
    ;(await wait('preview stack',()=>get('#fx-preview:enabled'))).click()
    await wait('layer image',()=>ready()&&get('#fx-after[aria-pressed=true]'))
    check(dialog.scrollWidth<=dialog.clientWidth+1,'Layer overflow')
    get('#fx-export').click()
    await wait('export',()=>get('.fx-result')?.textContent.includes('3 PNG'))
    const before=await state()
    check(original.revision===before.revision&&original.tick.at===before.tick.at&&original.flags.undo===before.flags.undo,'Preview changed scene')
    get('#fx-apply').click()
    await wait('applied',async()=>!get('#fx-editor')&&(await state()).fxLive)
    const after=await state()
    check(!!after.flags.undo&&after.sceneFx.params==='Mix=0.9'&&original.tick.at===after.tick.at,'Apply')
    await sleep(380)
    const removed=await action('undo')
    check(!removed.sceneFx&&!removed.fxLive,'Undo effect')
    const restored=await action('redo')
    check(restored.fxLive&&restored.sceneFx.params==='Mix=0.9'&&restored.sceneFx.after?.length===1,'Redo effect')
    await action('seek',{frame:30})
    await sleep(550)
    const moved=await state()
    check(moved.tick.at===30&&moved.fxLive,'Seek with live FX')
    await action('save')
    await wait('save',async()=>!(await state()).tabs.find(tab=>tab.id===original.tab).dirty)
    await finish({pictures,frame:moved.tick.at,language:after.prefs.language,width:innerWidth,dialog:[r.width,r.height],applied:true,undo:true,redo:true,saved:true,layers:2,linked:true})
  }catch(e){await finish({error:String(e)})}
})()
