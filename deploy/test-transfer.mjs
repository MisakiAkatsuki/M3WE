import assert from 'node:assert/strict'
import {UpdateTransfer} from '../app/frontend/update-transfer.ts'
import {versionLabel} from '../app/frontend/version.ts'
import {publishedChanges,dailyNotes,compatibleNotes,historyPage,manifestLimit} from './changes.mjs'

assert.equal(versionLabel('27.105.1'),'2027.01.05.1')
assert.equal(versionLabel('26.1229.2'),'2026.12.29.2')
assert.equal(versionLabel('28.229.12'),'2028.02.29.12')
assert.equal(versionLabel('27.229.1'),'27.229.1')
assert.equal(versionLabel('1.2.3'),'1.2.3')

const change=(key,ja=key+' の変更',en='Changes in '+key)=>
  '## '+key+'\n\n### 日本語\n\n- '+ja+'\n\n### English\n\n- '+en+'\n\n'
const log=['20270101.11','20270101.2','20270101.10','20261231.9','20261227.2','20261227.1']
  .map(key=>change(key)).join('').replaceAll('\n','\r\n')
const rows=publishedChanges(log,'20270101.10')
assert.deepEqual(rows.map(row=>row.version),['27.101.10','27.101.2','26.1231.9','26.1227.2'])
assert.equal(dailyNotes(rows),[
  '### 日本語','#### 2027.01.01.10','- 20270101.10 の変更','#### 2027.01.01.2','- 20270101.2 の変更',
  '### English','#### 2027.01.01.10','- Changes in 20270101.10','#### 2027.01.01.2','- Changes in 20270101.2'
].join('\n\n'))
assert.throws(()=>publishedChanges(log,'20270101.3'))
assert.throws(()=>publishedChanges(log+change('20270101.2'),'20270101.10'))
assert.throws(()=>publishedChanges(change('20270101.1','変更','').split('### English')[0],'20270101.1'))
const large=publishedChanges(change('20270101.1','変更'.repeat(6000),'Full text'.repeat(1200)),'20270101.1')
assert(compatibleNotes(large[0]).length<=5000)
assert(dailyNotes(large).endsWith('Full text'.repeat(1200)))
const many=Array.from({length:10},(_,i)=>({...large[0],version:'27.101.'+(10-i)}))
const page=historyPage(many)
assert(page.history.length>0 && page.history.length<many.length)
assert.equal(page.historyBefore,many[page.history.length].version)
assert(Buffer.byteLength(JSON.stringify(page))<=manifestLimit)
assert(page.history.every(r=>r.ja===large[0].ja && r.en===large[0].en))
console.log('Daily release notes and paged bilingual history passed.')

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
