// Run with node scripts/test-gestures.mjs. No WebView or device needed.
import {strict as assert} from 'node:assert'
import {readFileSync} from 'node:fs'
import ts from 'typescript'

const file=readFileSync(new URL('../frontend/gestures.ts',import.meta.url),'utf8')
const js=ts.transpileModule(file,{compilerOptions:{target:ts.ScriptTarget.ES2022,module:ts.ModuleKind.ESNext}}).outputText
const {movement,navigation,trackpadDefaults}=await import('data:text/javascript;base64,'+Buffer.from(js).toString('base64'))
const wheel={deltaMode:0,deltaX:0,deltaY:100}
assert.equal(movement(wheel,'auto').axis,'zoom')
assert.equal(movement({...wheel,deltaX:2},'auto').axis,'pan')
assert.equal(movement({...wheel,deltaY:3},'auto').axis,'pan')
assert.equal(movement({...wheel,deltaMode:1,deltaY:3},'auto').axis,'zoom')
assert.equal(movement(wheel,'pan').axis,'pan')
assert.equal(movement({...wheel,deltaX:5},'zoom').axis,'zoom')
assert.equal(movement({...wheel,shiftKey:true},'zoom').axis,'pan')
assert.equal(movement({...wheel,altKey:true},'pan').axis,'orbit')
for(const key of ['ctrlKey','metaKey'])assert.equal(movement({...wheel,[key]:true},'pan').axis,'magnify')
const calls=[],queue=new Map()
let n=0
globalThis.requestAnimationFrame=callback=>{queue.set(++n,callback);return n}
globalThis.cancelAnimationFrame=id=>queue.delete(id)
const element=new EventTarget()
element.ownerDocument={defaultView:new EventTarget()}
const stop=navigation(element,'auto',async(op,args)=>{calls.push([op,args]);return true})
const emit=(type,fields)=>element.dispatchEvent(Object.assign(new Event(type,{cancelable:true}),fields))
async function frame(){
  for(const [id,fn] of Array.from(queue)){queue.delete(id);fn()}
  await Promise.resolve()
}
assert.equal(emit('gesturestart',{scale:1}),false)
emit('gesturechange',{scale:1.2})
emit('wheel',wheel)
emit('gesturechange',{scale:1.5})
emit('gestureend',{})
await frame()
assert.deepEqual(calls,[['magnify',{ratio:1.5}]])
emit('wheel',{...wheel,deltaX:2,deltaY:8})
emit('wheel',wheel)
emit('wheel',{...wheel,altKey:true,deltaX:5,deltaY:-2})
await frame()
await frame()
assert.deepEqual(calls[1],['orbit',{dx:-1,dy:-54,middle:true,ctrl:false,shift:false}])
assert.deepEqual(calls[2],['orbit',{dx:-3,dy:1.2,middle:false,ctrl:false,shift:false}])
emit('wheel',wheel)
stop()
assert.equal(emit('wheel',wheel),true)
await frame()
assert.equal(calls.length,3)
const resumed=navigation(element,'zoom',async(op,args)=>{calls.push([op,args]);return true})
emit('gesturestart',{scale:1})
emit('gesturechange',{scale:1.3})
element.ownerDocument.defaultView.dispatchEvent(new Event('blur'))
emit('wheel',wheel)
await frame()
assert.deepEqual(calls.at(-1),['zoom',{change:-6}])
emit('gesturestart',{scale:1})
emit('gesturechange',{scale:NaN})
emit('gesturecancel',{})
emit('wheel',{...wheel,ctrlKey:true,deltaY:-10})
await frame()
assert.deepEqual(calls.at(-1),['magnify',{ratio:Math.exp(.08)}])
assert.equal(calls.length,5)
resumed()
// An in-flight event from another document must not flush buffered input.
let complete
const delayed=navigation(element,'pan',async(op)=>{calls.push(op);await new Promise(r=>complete=r);return true})
emit('wheel',wheel)
await frame()
emit('wheel',{...wheel,altKey:true})
delayed()
complete()
await frame()
await frame()
assert.equal(calls.length,6)
assert.equal(queue.size,0)
// The wheel and trackpad have separate bindings. Settings apply to the
// selected action regardless of which finger combination invokes it.
const custom={...trackpadDefaults,twoFinger:'orbit',modified:'pan',
  reversePan:true,orbitSpeed:150,panSpeed:50,zoomSpeed:200,reverseZoom:true}
const smooth={...wheel,deltaX:10,deltaY:20}
assert.deepEqual(movement(smooth,'auto',true,custom),{axis:'orbit',x:-9,y:-18})
assert.deepEqual(movement({...smooth,altKey:true},'auto',true,custom),{axis:'pan',x:2.5,y:5})
assert.deepEqual(movement({...smooth,shiftKey:true},'auto',true,custom),{axis:'pan',x:2.5,y:5})
assert.equal(movement(smooth,'pan',true,custom).axis,'pan')
assert.deepEqual(movement(smooth,'zoom',true,custom),{axis:'zoom',x:0,y:2.4})
assert.equal(movement(smooth,'auto',true,{...custom,twoFinger:'zoom'}).axis,'zoom')
assert.equal(movement(smooth,'auto',true,{...custom,reverseOrbit:true}).x,9)
for(const device of [wheel,{...wheel,altKey:true},{...wheel,shiftKey:true},{...wheel,deltaMode:1,ctrlKey:true}])
  assert.deepEqual(movement(device,'auto',false,custom),movement(device,'auto',false))
assert.equal(movement({...smooth,ctrlKey:true},'auto',true,custom).y,.32)
assert.equal(movement({...smooth,ctrlKey:true},'auto',true,{...custom,pinch:false}).y,0)
assert.equal(movement(smooth,'pan',true,{...custom,panSpeed:900}).x,12.5)
assert.equal(movement(smooth,'pan',true,{...custom,panSpeed:NaN}).x,5)
const pinchCalls=[]
for(const pinch of [true,false]){
  const finish=navigation(element,'auto',async(op,args)=>{pinchCalls.push([op,args]);return true},{...custom,pinch})
  emit('gesturestart',{scale:1})
  emit('gesturechange',{scale:1.25})
  emit('gesturechange',{scale:2})
  emit('gestureend',{})
  await frame()
  finish()
}
assert.equal(pinchCalls.length,1)
assert.equal(pinchCalls[0][0],'magnify')
assert.ok(Math.abs(pinchCalls[0][1].ratio-.25)<1e-9)
console.log('Viewport gestures passed')
