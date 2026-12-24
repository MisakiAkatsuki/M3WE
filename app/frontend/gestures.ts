// Work-view navigation only. Wheel deltas are not absolute positions and
// pinch scales are relative to the start of a WebKit gesture.
export type ScrollMode='auto'|'pan'|'zoom'
type Axis='pan'|'orbit'|'zoom'|'magnify'
type Motion={axis:Axis,x:number,y:number}
type Wheel=Pick<WheelEvent,'deltaMode'|'deltaX'|'deltaY'|'shiftKey'|'ctrlKey'|'altKey'|'metaKey'>
const limit=(v:number,n:number)=>Number.isFinite(v)?Math.max(-n,Math.min(n,v)):0
export function movement(e:Wheel,mode:ScrollMode,continuous?:boolean):Motion{
  const unit=e.deltaMode===1?32:e.deltaMode===2?480:1
  const x=limit(e.deltaX*unit,800),y=limit(e.deltaY*unit,800)
  // WebView2 sends pinch as Ctrl+pixel wheel. Do not interpret that
  // synthetic event as a two-finger pan.
  if(e.ctrlKey||e.metaKey)return {axis:'magnify',x:0,y:limit(-y*.008,1)}
  if(e.altKey)return {axis:'orbit',x:-x*.6,y:-y*.6}
  if(e.shiftKey||mode==='pan'||(mode==='auto'&&(continuous??smoothWheel(e))))
    return {axis:'pan',x:-x*.5,y:-y*.5}
  return {axis:'zoom',x:0,y:-y*.06}
}
function smoothWheel(e:Wheel){
  return e.deltaMode===0&&(!!e.deltaX||!Number.isInteger(e.deltaY)||Math.abs(e.deltaY)<50)
}
export function navigation(element:HTMLElement,mode:ScrollMode,send:(op:string,args:Record<string,unknown>)=>Promise<boolean>){
  let scale=0,active=true,scheduled=0,sending=false
  let last=-Infinity,continuous=false
  const pending:Motion[]=[]
  function schedule(){
    if(active&&!scheduled&&!sending&&pending.length)scheduled=requestAnimationFrame(()=>{scheduled=0;void drain()})
  }
  function queue(motion:Motion){
    if(!motion.x&&!motion.y)return
    const p=pending.at(-1)
    if(p&&p.axis===motion.axis){p.x+=motion.x;p.y+=motion.y}
    else pending.push(motion)
    schedule()
  }
  async function drain(){
    const p=pending.shift()
    if(!active||!p)return
    sending=true
    try{
      if(p.axis==='magnify')await send('magnify',{ratio:Math.exp(limit(p.y,Math.log(10)))})
      else if(p.axis==='zoom')await send('zoom',{change:limit(p.y,120)})
      else await send('orbit',{dx:limit(p.x,1600),dy:limit(p.y,1600),middle:p.axis==='pan',ctrl:false,shift:false})
    }finally{sending=false;schedule()}
  }
  function wheel(e:WheelEvent){
    e.preventDefault()
    if(scale)return
    // Latch the device classification until this scroll ends. A fast
    // trackpad flick can contain the same large delta as a mouse notch.
    if(e.timeStamp-last>160)continuous=smoothWheel(e)
    last=e.timeStamp
    queue(movement(e,mode,continuous))
  }
  function gesture(e:Event){
    e.preventDefault()
    if(e.type==='gestureend'||e.type==='gesturecancel'){scale=0;last=-Infinity;return}
    const next=(e as Event&{scale?:number}).scale??1
    if(!Number.isFinite(next)||next<=0)return
    if(e.type==='gesturechange'&&scale)queue({axis:'magnify',x:0,y:Math.log(next/scale)})
    scale=next
  }
  function cancel(){
    scale=0
    last=-Infinity
    pending.length=0
    if(scheduled)cancelAnimationFrame(scheduled)
    scheduled=0
  }
  const owner=element.ownerDocument?.defaultView
  owner?.addEventListener('blur',cancel)
  const events=['gesturestart','gesturechange','gestureend','gesturecancel']
  element.addEventListener('wheel',wheel,{passive:false})
  for(const name of events)element.addEventListener(name,gesture,{passive:false})
  return ()=>{
    active=false
    cancel()
    owner?.removeEventListener('blur',cancel)
    element.removeEventListener('wheel',wheel)
    for(const name of events)element.removeEventListener(name,gesture)
  }
}
