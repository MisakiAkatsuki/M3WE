import assert from 'node:assert/strict'
import {UpdateTransfer} from '../app/frontend/update-transfer.ts'
import {versionLabel} from '../app/frontend/version.ts'

assert.equal(versionLabel('27.105.1'),'2027.01.05.1')
assert.equal(versionLabel('26.1229.2'),'2026.12.29.2')
assert.equal(versionLabel('28.229.12'),'2028.02.29.12')
assert.equal(versionLabel('27.229.1'),'27.229.1')
assert.equal(versionLabel('1.2.3'),'1.2.3')

const tick=()=>new Promise(resolve=>setImmediate(resolve))
const registration=Promise.withResolvers()
let began=0,released=0,cancelled=0
const setup=new UpdateTransfer({
  listen:()=>registration.promise,
  fetch:async()=>{began++},
  cancel:async()=>{cancelled++}
})
const pending=setup.run(()=>assert.fail())
setup.stop()
registration.resolve(()=>{released++})
assert.equal(await pending,'cancelled')
assert.deepEqual([began,cancelled,released],[0,0,1])
for(const abortFirst of [true,false]){
  const transfer=Promise.withResolvers(),abort=Promise.withResolvers()
  let progress,done=false
  const calls=[]
  const native={
    listen:async report=>{progress=report;return ()=>{released++}},
    fetch:()=>transfer.promise,
    cancel:()=>{cancelled++;return abort.promise}
  }
  const current=new UpdateTransfer(native)
  const settled=current.run(bytes=>calls.push(bytes)).then(status=>{done=true;return status})
  await tick()
  const previous=progress
  progress(current.id,1,2)
  current.stop()
  current.stop()
  previous(current.id,2,2)
  if(abortFirst)abort.resolve()
  else transfer.reject('late network error')
  await tick()
  assert.equal(done,false,'cancel and transfer must both settle')
  if(abortFirst)transfer.resolve()
  else abort.resolve()
  assert.equal(await settled,'cancelled')
  const retry=Promise.withResolvers()
  const next=new UpdateTransfer({...native,fetch:()=>retry.promise})
  const again=next.run(bytes=>calls.push(bytes))
  await tick()
  previous(current.id,3,3)
  progress(current.id,4,4)
  progress(next.id,5,5)
  retry.resolve()
  assert.equal(await again,undefined)
  assert.deepEqual(calls,[1,5])
}
assert.equal(cancelled,2)
assert.equal(released,5)
console.log('Cancel before listening, both completion orders, late progress and retry passed.')
