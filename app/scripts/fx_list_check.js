// Isolated editor check. Run twice on the same test project, with M3WE_CHECK_FX=list
// or list-shots. The debug picker returns the local mme-sweep.fx (no system UI).
void (async()=>{
  const {invoke}=window.__TAURI_INTERNALS__
  const emit=(event,payload)=>invoke('plugin:event|emit',{event,payload})
  const act=(op,args={})=>invoke('perform',{tab:null,basis:null,action:{op,...args}})
  const state=()=>act('state')
  const sleep=ms=>new Promise(resolve=>setTimeout(resolve,ms))
  const get=selector=>document.querySelector(selector)
  const rows=()=>Array.from(document.querySelectorAll('.fx-layer'))
  const files=s=>s.sceneFx?[s.sceneFx,...s.sceneFx.after??[]].map(x=>x.file.split(/[\\/]/).pop()):[]
  const report={steps:[],screens:[]}
  const pass=label=>report.steps.push(label)
  const check=(test,label)=>{if(!test)throw Error(label)}
  async function wait(label,read){
    const end=performance.now()+90000
    do{
      const error=get('#fx-editor .fx-error[role=alert]')
      if(error)throw Error(label+' / '+error.textContent)
      const result=await read()
      if(result)return result
      await sleep(60)
    }while(performance.now()<end)
    throw Error(label)
  }
  async function click(id){
    const el=await wait(id,()=>get('#'+id+':enabled'))
    el.click()
    await sleep(60)
  }
  async function set(sel,value){
    const el=get(sel)
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el),'value').set.call(el,value)
    el.dispatchEvent(new Event('input',{bubbles:true}))
    await sleep(75)
  }
  async function shot(id){
    if(!window.__fxCapture)return
    const file=get('#fx-file')
    if(file)file.scrollLeft=file.scrollWidth
    await sleep(650)
    await emit('editor-list-shot',id)
    const image=await wait('capture '+id,()=>window.__fxShot?.id===id&&window.__fxShot)
    report.screens.push(image)
  }
  function order(){
    return rows().map(el=>el.title.split(/[\\/]/).pop()).join(',')
  }
  function checkReview(){
    check(!get('#fx-trust').checked&&get('#fx-apply').disabled&&get('#fx-preview').disabled,'Permission required')
    check(!get('#fx-link').checked,'Unexpected AE access')
  }
  const names=['Exposure.fx','Contrast.fx','Temperature.fx','Saturation.fx','mme-sweep.fx','Vignette.fx']
  async function applied(n){
    await click('fx-apply')
    await wait('live stack',async()=>!get('#fx-editor')&&get('.scene-fx-state[data-live=true]')&&(await state()).fxLive)
    check(files(await state()).join(',')===names.slice(0,n).join(','),'Applied order')
    pass('applied '+n)
  }
  try{
    await wait('scene with FX controls',async()=>get('.timeline')&&get('#scene-fx-add:enabled')&&(await state()).actors.length)
    const original=await state()
    report.scene=[original.fxEngine,original.actors.length,original.size,original.tick.at,innerWidth,innerHeight]
    if(original.sceneFx){
      check(!original.fxLive&&files(original).join(',')===names.join(','),'Restore six without running FX')
      check(get('.scene-fx-state[data-live=false]'),'No stopped state')
      await shot(4)
      await click('scene-fx-edit')
      await wait('restored editor',()=>get('#fx-editor:modal')&&rows().length===names.length)
      checkReview()
      check(order()===names.join(',')&&original.sceneFx.after[3].params==='Mix=0.25','Restore controls and order')
      pass('restored six, inactive')
      await click('fx-trust')
      await applied(6)
      check(original.revision===(await state()).revision,'Reactivation changed the project')
      pass('reapplied')
      await emit('editor-check-finished',report)
      return
    }
    if(original.tick.at!==30)await act('seek',{frame:30})
    await sleep(750)
    await shot(1)
    await click('scene-fx-add')
    const sweep=await wait('first file',()=>get('#fx-file')?.value.endsWith('mme-sweep.fx')&&get('#fx-file').value)
    checkReview()
    const path=name=>sweep.slice(0,-'mme-sweep.fx'.length)+name
    async function append(file){
      const n=rows().length
      await click('fx-add')
      await wait('new layer',()=>rows().length===n+1&&get('#fx-file').value==='')
      await set('#fx-file',path(file))
    }
    await set('#fx-file',path(names[0]))
    for(const name of names.slice(1,4))await append(name)
    check(order()===names.slice(0,4).join(','),'First four')
    await click('fx-trust')
    await applied(4)
    await click('scene-fx-add')
    await wait('append via scene',()=>get('#fx-file')?.value===sweep&&rows().length===5)
    checkReview()
    check(order()===names.slice(0,5).join(','),'Append kept the first four')
    await set('#fx-params','Mix=0.25')
    await append(names[5])
    await click('fx-up')
    check(rows()[4].title===path(names[5]),'Move up')
    await click('fx-down')
    check(order()===names.join(','),'Move down')
    pass('added fifth and sixth, reordered')
    // Exercise scrolling on the actual list without compiling unnecessary shaders.
    const area=get('.fx-layers')
    while(area.scrollHeight<=area.clientHeight){
      const height=area.scrollHeight
      await append(names[0])
      check(area.scrollHeight>height,'List did not grow')
    }
    const row=get('.fx-layer[aria-pressed=true]').getBoundingClientRect()
    check(area.scrollTop>0&&row.bottom<=area.getBoundingClientRect().bottom+1,'Selected row not revealed')
    report.scrollAt=rows().length
    while(rows().length>names.length){
      const count=rows().length
      await click('fx-delete')
      check(rows().length===count-1,'Delete')
    }
    check(order()===names.join(',')&&!get('#fx-add').disabled,'Add remains enabled')
    checkReview()
    pass('scrolled and deleted')
    await click('fx-trust')
    await click('fx-preview')
    await wait('preview',()=>get('.fx-display img')?.naturalWidth>0&&get('#fx-after[aria-pressed=true]'))
    const box=get('#fx-editor')
    check(box.scrollWidth<=box.clientWidth+1,'Dialog overflow')
    pass('preview')
    await shot(2)
    await applied(6)
    await shot(3)
    const undone=await act('undo')
    check(files(undone).length===4,'Undo to four')
    const redone=await act('redo')
    check(files(redone).join(',')===names.join(',')&&redone.fxLive,'Redo to six')
    pass('undo and redo')
    await act('save')
    await wait('saved',async()=>!(await state()).tabs.find(t=>t.id===original.tab).dirty)
    pass('saved')
    await emit('editor-check-finished',report)
  }catch(e){
    await emit('editor-check-finished',{...report,error:String(e),rows:order()})
  }
})()
