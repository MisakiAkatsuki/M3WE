// Public releases use a Japanese calendar date and a build counter.
// Windows, Cargo, npm and the updater compare the three numeric fields YY.(MMDD as integer).N.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import {fileURLToPath,pathToFileURL} from 'node:url'
const root=new URL('../',import.meta.url)
export function calendar(day,build) {
  assert.match(day,/^20[1-9]\d{5}$/,'Pass YYYYMMDD, in Japan time')
  const y=+day.slice(0,4),m=+day.slice(4,6),d=+day.slice(6)
  const actual=new Date(Date.UTC(y,m-1,d)).toISOString().slice(0,10).replaceAll('-','')
  assert.equal(actual,day,'Not a valid calendar date')
  assert.match(String(build),/^[1-9]\d{0,4}$/,'Build numbers start at 1')
  assert(+build<=65535)
  return {date:day,build:+build,version:[y%100,m*100+d,build].join('.'),label:day+'.'+build}
}
export function release(version) {
  assert.match(version,/^\d{2}\.\d{3,4}\.\d+$/)
  const [year,md,n]=version.split('.')
  const info=calendar('20'+year+md.padStart(4,'0'),n)
  assert.equal(info.version,version)
  return info
}
function compare(a,b){return a.date.localeCompare(b.date)||a.build-b.build}
export function japanDay(now=new Date()){
  const parts=new Intl.DateTimeFormat('en-CA',{timeZone:'Asia/Tokyo',year:'numeric',month:'2-digit',day:'2-digit'}).formatToParts(now)
  return ['year','month','day'].map(k=>parts.find(x=>x.type===k).value).join('')
}
function setVersion(day,number){
  const file=path=>fileURLToPath(new URL(path,root))
  const read=path=>fs.readFileSync(file(path),'utf8')
  const current=release(JSON.parse(read('app/tauri.conf.json')).version)
  const next=calendar(day,number??(current.date===day?current.build+1:1))
  assert(compare(current,next)<0,'New build must be newer than the current build')
  const edits=[]
  function replace(path,pattern,count){
    let n=0
    const updated=read(path).replace(pattern,(all,start,v,end)=>{
      assert.equal(v,current.version,'Version mismatch in '+path)
      n++
      return start+next.version+end
    })
    assert.equal(n,count,'Expected version fields in '+path)
    edits.push([path,updated])
  }
  const js=/^([ ]*"version":\s*")([^"]+)(")/m
  replace('app/tauri.conf.json',js,1)
  replace('app/package.json',js,1)
  replace('app/package-lock.json',/(^  "version":\s*"|^    "":\s*\{\s*"name":\s*"m3we",\s*"version":\s*")([^"]+)(")/gm,2)
  replace('app/Cargo.toml',/^(version\s*=\s*")([^"]+)(")/m,1)
  replace('app/Cargo.lock',/^(name = "m3we"\r?\nversion = ")([^"]+)(")/m,1)
  for (const [path,content] of edits) fs.writeFileSync(file(path),content)
  console.log('Version '+next.version+' · Add release notes under ## '+next.label+' in CHANGELOG.md')
}
if(process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href){
  const [command,day,number]=process.argv.slice(2)
  if(command==='next'){
    setVersion(day||japanDay(),number)
  }else if(command==='test'){
    assert.equal(release('26.101.1').label,'20260101.1')
    assert.equal(release('26.1225.2').label,'20261225.2')
    assert.equal(calendar('20280229',1).version,'28.229.1')
    assert.throws(()=>calendar('20270229',1))
    assert.throws(()=>release('26.0101.0'))
    assert.equal(japanDay(new Date('2026-12-31T15:00:00Z')),'20270101')
    assert(compare(release('26.1231.22'),release('27.101.1'))<0)
    assert(compare(release('26.1225.1'),release('26.1225.2'))<0)
    console.log('Calendar checks passed')
  }else throw Error('Usage: node deploy/calendar.mjs next [YYYYMMDD [build]] | test')
}
