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
    if(file&&file.value)check(file.parentElement.dataset.name===file.value.split(/[\\/]/).pop(),'File label')
    await sleep(650)
    await emit('editor-list-shot',id)
    const image=await wait('capture '+id,()=>window.__fxShot?.id===id&&window.__fxShot)
    report.screens.push(image)
  }
  function order(){
    return rows().map(el=>el.title.split(/[\\/]/).pop()).join(',')
  }
  function checkEditor(){
    check(!get('#fx-engine')&&!get('.fx-controls option[value="native"]'),'No renderer choice')
    check(!get('#fx-trust')&&!get('#fx-link')&&!get('.fx-controls input[type=checkbox]'),'No redundant prompts')
  }
  async function isLinked(s){
    return invoke('edit_fx',{tab:s.tab,request:{op:'link-status'}})
  }
  function alignment(){
    const all=selector=>Array.from(document.querySelectorAll(selector))
    const rows=all('.fx-controls .fx-row').filter(el=>el.getBoundingClientRect().height>0)
    const starts=rows.map(r=>r.getBoundingClientRect().left)
    const inputs=rows.map(r=>r.lastElementChild.getBoundingClientRect().left)
    const ends=rows.map(r=>r.lastElementChild.getBoundingClientRect().right)
    const spread=a=>Math.max(...a)-Math.min(...a)
    check(rows.length&&[starts,inputs,ends].every(a=>spread(a)<=1),'Row edges')
    const box=get('#fx-editor').getBoundingClientRect()
    const controls=get('.fx-controls')
    check(box.right<=innerWidth+1&&box.bottom<=innerHeight+1&&box.x>=0&&box.y>=0,'Window fit')
    check(controls.scrollWidth<=controls.clientWidth+1&&get('#fx-editor').scrollWidth<=box.width+1,'Horizontal fit')
    report.alignment={rows:rows.length,gaps:[starts,inputs,ends].map(spread),dialog:[box.width,box.height],scale:devicePixelRatio}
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
    check(original.fxAvailable,'Effects available')
    report.scene=[navigator.platform,original.actors.length,original.size,original.tick.at,innerWidth,innerHeight]
    if(window.__fxController){
      const [source,target]=window.__fxController
      const bound=s=>s.sceneFx?.controllers?.[source]===target
      const preview=async()=>{
        await click('fx-preview')
        return wait('completed preview',()=>get('#fx-after[aria-pressed=true]')&&get('.fx-display img')?.naturalWidth&&!get('#fx-apply').disabled&&get('.fx-display img').src)
      }
      await click('scene-fx-edit')
      await wait('controller editor',()=>get('#fx-editor:modal')&&rows().length===1)
      checkEditor()
      check(!get('.fx-display img')&&!original.fxLive,'No project execution')
      get('.fx-resources summary').click()
      if(!bound(original)){
        check(!get('#fx-ref-name'),'No options before detection')
        const before=await preview()
        check(get('#fx-ref-name')?.value===source,'Unresolved reference')
        const select=get('#fx-ref-target')
        check(select.value===''&&Array.from(select.options).some(o=>o.value===target),'Explicit controller choice')
        select.value=target
        select.dispatchEvent(new Event('change',{bubbles:true}))
        await wait('refresh needed',()=>get('#fx-after').disabled)
        const image=await preview()
        check(image!==before&&get('#fx-ref-target')?.value===target,'Binding changed preview')
        alignment()
        await shot(6)
        pass('missing reference, scene file, changed preview')
      }else{
        check(get('#fx-ref-name')?.value===source&&get('#fx-ref-target')?.value===target,'Restored reference')
        check(await isLinked(original),'Automatic AE link on disk')
        pass('restored reference')
      }
      await click('fx-apply')
      const result=await wait('reference live',async()=>!get('#fx-editor')&&(await state()).fxLive&&state())
      check(files(result).length===1&&files(result)[0]===files(original)[0]&&bound(result)&&await isLinked(result),'Controller applied')
      pass('same effect, assigned controller and AE link')
      if(!bound(original)){
        await act('save')
        await wait('saved',async()=>!(await state()).tabs.find(t=>t.id===original.tab).dirty)
        pass('saved controller')
      }else check(result.revision===original.revision,'No edit on reapply')
      await emit('editor-check-finished',report)
      return
    }
    if(window.__fxAssignments){
      // Use the user's actual controls. The fixture names the targets to
      // select, not the expected number or order reported by the renderer.
      const expected=window.__fxAssignments
      const matches=s=>s.sceneFx?.assignments?.length===expected.length &&
        expected.every((a,i)=>['object','effect','target','subset'].every(k=>
          (a[k]??'')===(s.sceneFx.assignments[i][k]??'')))
      const reopen=!!original.sceneFx?.assignments?.length
      check(original.sceneFx&&!original.fxLive&&expected.length,'Saved inactive effect')
      await click('scene-fx-edit')
      await wait('saved editor',()=>get('#fx-editor:modal')&&rows().length===1)
      checkEditor()
      check(!get('.fx-display img')&&get('#fx-apply:enabled')&&get('#fx-preview:enabled'),'Ready, no automatic project execution')
      get('.fx-range summary').click()
      pass('preview from range start')
      const preview=async()=>{
        if(!get('.fx-range').open)get('.fx-range summary').click()
        await click('fx-history')
        return wait('rendered preview',()=>get('#fx-after[aria-pressed=true]')&&get('.fx-display img')?.naturalWidth&&get('.fx-display img').src)
      }
      if(!reopen){
        const unassigned=await preview()
        get('.fx-assignments summary').click()
        for(const a of expected){
          await click('fx-add-assignment')
          checkEditor()
          const prefix='.fx-assignment:last-of-type '
          const select=get(prefix+'select')
          check(select&&Array.from(select.options).some(o=>o.value===a.target),'Listed target '+a.target)
          select.value=a.target
          select.dispatchEvent(new Event('change',{bubbles:true}))
          await sleep(75)
          await set(prefix+'input[list]',a.object)
          if(a.subset)await set(prefix+'label input:not([list])',a.subset)
          if(a.target==='@main'){
            check(!get(prefix+'input[aria-label]')&&a.effect==='self','Main target uses the current FX')
          }else await set(prefix+'input[aria-label]',a.effect)
        }
        check(get('#fx-apply:enabled'),'Ready after assignment')
        pass('listed targets without extra prompts')
        const assigned=await preview()
        check(assigned!==unassigned,'Same preview before and after assignments')
        get('.fx-range').open=false
        const top=get('.fx-controls')
        top.scrollTop=0
        alignment()
        check(top.scrollWidth<=top.clientWidth+1,'Assignments horizontal overflow')
        await shot(5)
        pass('assigned preview changed')
      }else{
        check(matches(original)&&await isLinked(original),'Saved assignments and local link')
        pass('restored inactive assignments')
        await preview()
      }
      await click('fx-apply')
      const live=await wait('assignment live',async()=>!get('#fx-editor')&&(await state()).fxLive&&state())
      check(matches(live),'Applied assignments')
      check(await isLinked(live),'Automatic AE link')
      pass('automatic AE link')
      if(!reopen){
        check(!(await act('undo')).sceneFx?.assignments?.length,'Undo assignments')
        check(matches(await act('redo')),'Redo assignments')
        await act('save')
        await wait('saved',async()=>!(await state()).tabs.find(t=>t.id===original.tab).dirty)
        check(await isLinked(await state()),'Saved AE link')
        pass('apply, undo, redo, save')
      }else{
        check(live.revision===original.revision,'Reapplying changed project')
        pass('reapplied without editing')
      }
      await emit('editor-check-finished',report)
      return
    }
    // A project saved before automatic selection can request a legacy
    // renderer. Opening it must not execute it or modify the saved stack.
    if(original.sceneFx?.native && files(original).length===1){
      check(!original.fxLive,'Unexpected execution on open')
      await click('scene-fx-edit')
      await wait('saved single effect',()=>get('#fx-editor:modal')&&rows().length===1)
      checkEditor()
      check(get('#fx-file').value===original.sceneFx.file,'Saved file')
      pass('legacy setting inactive, automatic renderer')

      await click('fx-preview')
      const image=await wait('preview',()=>get('#fx-after[aria-pressed=true]')&&get('.fx-display img')?.naturalWidth&&get('.fx-display img').src)
      await click('fx-before')
      await wait('original image',()=>get('.fx-display img')?.naturalWidth&&get('.fx-display img').src!==image)
      await click('fx-after')
      await wait('restore effect',()=>get('.fx-display img')?.naturalWidth&&get('.fx-display img').src===image)
      check(!get('#fx-engine')&&get('#fx-editor').scrollWidth<=get('#fx-editor').clientWidth+1,'Automatic preview layout')
      pass('preview and compare')
      const layout=()=>['#fx-editor','.fx-display','#fx-frame','#fx-add','#fx-opacity','.fx-resources summary','#fx-preview','#fx-apply'].flatMap(selector=>{
        const {x,y,width,height}=get(selector).getBoundingClientRect()
        return [x,y,width,height]
      })
      const positions=layout(),opacity=get('#fx-opacity').value
      await set('#fx-opacity',opacity==='80'?'90':'80')
      await wait('previous result',()=>get('#fx-after').disabled)
      check(get('.fx-display img').src===image,'Keep previous picture')
      check(layout().every((v,i)=>Math.abs(v-positions[i])<1),'Stable layout during edit')
      await set('#fx-opacity',opacity)
      await wait('restored preview',()=>get('#fx-after[aria-pressed=true]'))
      check(layout().every((v,i)=>Math.abs(v-positions[i])<1),'Stable layout after edit')
      pass('stable preview while editing opacity')
      await shot(2)
      await click('fx-apply')
      const live=await wait('live',async()=>!get('#fx-editor')&&(await state()).fxLive&&state())
      check(live.revision===original.revision&&JSON.stringify(live.sceneFx)===JSON.stringify(original.sceneFx),'Project changed')
      pass('applied without changing project')
      await emit('editor-check-finished',report)
      return
    }
    if(original.sceneFx){
      check(!original.fxLive&&files(original).join(',')===names.join(','),'Restore six without running FX')
      check(get('.scene-fx-state[data-live=false]'),'No stopped state')
      await shot(4)
      await click('scene-fx-edit')
      await wait('restored editor',()=>get('#fx-editor:modal')&&rows().length===names.length)
      checkEditor()
      check(order()===names.join(',')&&original.sceneFx.after[3].params==='Mix=0.25','Restore controls and order')
      pass('restored six, inactive')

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
    checkEditor()
    await wait('auto preview',()=>get('#fx-after[aria-pressed=true]')&&get('.fx-display img')?.naturalWidth&&!get('#fx-before').disabled)
    alignment()
    pass('previewed picked file automatically')
    const path=name=>sweep.slice(0,-'mme-sweep.fx'.length)+name
    async function append(file){
      const n=rows().length
      await click('fx-add')
      await wait('new layer',()=>rows().length===n+1&&get('#fx-file').value===sweep)
      await set('#fx-file',path(file))
    }
    await set('#fx-file',path(names[0]))
    for(const name of names.slice(1,4))await append(name)
    check(order()===names.slice(0,4).join(','),'First four')

    await applied(4)
    await click('scene-fx-add')
    await wait('append via scene',()=>get('#fx-file')?.value===sweep&&rows().length===5)
    checkEditor()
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
    checkEditor()
    pass('scrolled and deleted')

    await click('fx-preview')
    await wait('preview',()=>get('.fx-display img')?.naturalWidth>0&&get('#fx-after[aria-pressed=true]'))
    const box=get('#fx-editor')
    check(box.scrollWidth<=box.clientWidth+1,'Dialog overflow')
    alignment()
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
    check(await isLinked(await state()),'AE follows saved stack')
    pass('saved and linked')
    await emit('editor-check-finished',report)
  }catch(e){
    await emit('editor-check-finished',{...report,error:String(e),rows:order()})
  }
})()
