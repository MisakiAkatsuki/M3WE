async step => {
  const {invoke}=window.__TAURI_INTERNALS__
  const emit=(event,payload)=>invoke('plugin:event|emit',{event,payload})
  const state=()=>invoke('perform',{tab:null,basis:null,action:{op:'state'}})
  const get=s=>document.querySelector(s)
  const report={step,progress:[],stages:[]}
  const pause=()=>new Promise(r=>setTimeout(r,12))
  const check=(ok,reason)=>{if(!ok)throw new Error(reason)}
  // Times exclude startup, test setup, image comparison and process shutdown.
  let start=performance.now()
  const elapsed=()=>Math.round(performance.now()-start)
  const wait=async (label,fn)=>{
    const deadline=performance.now()+180000
    do{
      const value=await fn()
      if(value)return value
      await pause()
    }while(performance.now()<deadline)
    throw Error(label+' '+(get('.model-preview')?.textContent||''))
  }
  function signature(image){
    const c=document.createElement('canvas')
    c.width=image.naturalWidth
    c.height=image.naturalHeight
    const ctx=c.getContext('2d')
    ctx.drawImage(image,0,0)
    const bytes=ctx.getImageData(0,0,c.width,c.height).data
    let h=2166136261, visible=0
    for(let i=0;i<bytes.length;i+=4){
      if(bytes[i+3])visible++
      for(let j=i;j<i+4;j++)h=Math.imul(h^bytes[j],16777619)
    }
    return [c.width,c.height,visible,(h>>>0).toString(16)]
  }
  async function axes(before){
    const row=()=>get('.view-axes')
    const label=()=>get('.stage-label')?.textContent.trim()||''
    const buttons=()=>[...document.querySelectorAll('.view-axes button')]
    function verifyTargets(){
      for(const b of buttons()){
        const r=b.getBoundingClientRect()
        const x=r.left+r.width/2,y=r.top+r.height/2
        check(document.elementFromPoint(x,y)?.closest('button')===b,'Hidden axis '+b.title)
      }
    }
    const shot=async id=>{
      await new Promise(resolve=>setTimeout(resolve,650))
      verifyTargets()
      await emit('work-axis-shot',id)
      const image=await wait('editor snapshot',()=>window.__axisShot?.id===id&&window.__axisShot)
      check(image.ok,'Could not capture the editor')
    }
    const action=async(op,args={})=>{
      const value=await invoke('perform',{action:{op,...args},tab:before.tab,basis:null})
      if(value.v)await emit('workspace',value)
      else if(value.tick)await emit('tick',value.tick)
      return value
    }
    await wait('work axes',row)
    await action('view',{side:0})
    await wait('front',()=>label().startsWith('正面'))
    const drag={dx:66,dy:48,middle:false,shift:false,ctrl:false}
    const orbit=await action('orbit',drag)
    await wait('live rotation',()=>buttons().length===6&&label().startsWith(orbit.tick.workLabel))
    verifyTargets()
    const positions=()=>buttons().map(b=>[b.dataset.side,b.style.left,b.style.top])
    report.oblique=positions()
    await shot(1)
    const pan=await action('orbit',{...drag,middle:true,dx:1,dy:0})
    const zoom=await action('magnify',{ratio:1.02})
    check([pan,zoom].every(v=>JSON.stringify(v.tick.workAxes)===JSON.stringify(orbit.tick.workAxes)),'Pan or zoom rotated the axes')
    check(JSON.stringify(positions())===JSON.stringify(report.oblique),'The indicator moved while zooming')
    const names=['正面','背面','左面','右面','上面','下面']
    const facing=['−Z','Z','X','−X','Y','−Y']
    report.sides=[]
    for(const side of [2,3,4,5,0,1]){
      const button=get('.view-axes button[data-side="'+side+'"]')
      check(button&&button.title.includes(names[side]),'Missing '+names[side])
      verifyTargets()
      button.click()
      await wait('axis click '+names[side],()=>label().startsWith(names[side])&&buttons().length===5)
      const centre=buttons().find(b=>b.style.left==='50%'&&b.style.top==='50%')
      check(centre?.textContent===facing[side]&&Number(centre.dataset.side)===(side^1),'Incorrect centre at '+names[side])
      report.sides.push([side,label(),centre.textContent])
      if(side===4)await shot(2)
    }
    const snapshot=s=>JSON.stringify([s.tick.at,s.rig.cuts,s.rig.aimPoint,s.rig.out,s.rig.perspective,
      s.rows.filter(r=>r.target==='Camera'),s.tabs.map(t=>t.dirty)])
    check(snapshot(before)===snapshot(await state()),'A click modified the output camera or timeline')
    await action('camera',{output:true})
    await wait('output camera hides axes',()=>!row())
    await action('camera',{output:false})
    await wait('return to work view',()=>row()&&label().startsWith('背面'))
    report.outputUnchanged=true
  }
  try{
    await wait('empty project',async()=>get('.timeline')&&get('.scope-switch')&&!(await state()).busy.opens)
    const first=await state()
    check(!first.startScreen&&!first.actors.length&&first.tabs.length===1,'Expected a new empty project')
    let finalImage, lastImage, lastPhase
    start=performance.now()
    await emit('model-check-drop',{})
    const go=await wait('model chooser',()=>{
      const dialog=get('dialog.model-add')
      if(!dialog)return
      report.dialogMs??=elapsed()
      const error=get('.model-error')
      check(!error,error?.textContent)
      const bar=get('.model-add progress')
      if(bar){
        const v=bar.hasAttribute('value')?bar.value+'/'+bar.max:'waiting'
        if(report.progress.at(-1)!==v)report.progress.push(v)
      }
      const add=get('dialog.model-add .model-add-actions button.workflow-primary:enabled')
      if(add)report.enableMs??=elapsed()
      const img=get('.model-preview img')
      // The last material may be outside the camera. Its completion can
      // change the phase without changing a single pixel of the PNG.
      const phase=img?.dataset.phase||'complete'
      if(img?.complete&&img.naturalWidth&&img.getBoundingClientRect().width&&(img.src!==lastImage||phase!==lastPhase)){
        if(phase==='complete')report.sameLastImage=img.src===lastImage
        lastImage=img.src
        lastPhase=phase
        report.firstMs??=elapsed()
        report.stages.push([phase,elapsed()])
        if(phase==='complete'){
          report.fullMs=elapsed()
          finalImage=img
        }
      }
      if(step==='cancel'&&add&&!finalImage)return get('dialog.model-add .model-add-actions button:not(.workflow-primary)')
      if(add&&(finalImage||step==='early'))return add
    })
    report.clickMs=elapsed()
    go.click()
    if(step==='cancel'){
      await wait('cancel',()=>!get('dialog.model-add'))
      check(!(await state()).actors.length,'Cancellation modified the project')
    }else{
      await wait('first view',()=>window.__modelPixels)
      report.editorMs=Math.round(window.__modelPresented-start)
      report.afterClickMs=report.editorMs-report.clickMs
      report.view=window.__modelPixels
      check(report.view.sha256&&!report.view.error,'Missing viewport readback')
      if(finalImage)report.final=signature(finalImage)
      const s=await state()
      check(s.actors.length===1&&!get('dialog.model-add'),'Unexpected imported model count')
      report.frame=s.tick.at
      report.work=!s.camera
      if(step==='axes')await axes(s)
    }
  }catch(e){report.error=String(e)}
  await emit('editor-check-finished',report)
}
