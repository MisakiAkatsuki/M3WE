// Generate the native bundle's dependency notices from the actual locked build.
// Only the resulting texts go in Contents/Resources. No developer paths.
import {execFileSync} from 'node:child_process'
import {readFileSync,readdirSync} from 'node:fs'
import {dirname,join} from 'node:path'
import {fileURLToPath} from 'node:url'
import assert from 'node:assert/strict'

process.chdir(fileURLToPath(new URL('../',import.meta.url)))
const read=path=>readFileSync(path,'utf8').replaceAll('\r\n','\n').trim()
const target='aarch64-apple-darwin'
const cargo=(cmd,...args)=>execFileSync('cargo',[cmd,'--offline','--locked','--features','mmd-io,mme-runtime',...args],
  {encoding:'utf8',maxBuffer:32*1024*1024})
const used=new Set(cargo('tree','--target',target,'-e','normal','--prefix','none','--format','{p}')
  .trim().split(/\r?\n/).slice(1).map(row=>row.split(' ').slice(0,2).join(' ')))
const meta=JSON.parse(cargo('metadata','--filter-platform',target,'--format-version','1'))
const pkgs=meta.packages.filter(p=>used.has(p.name+' v'+p.version))
assert.equal(pkgs.length,used.size)
const texts=new Map(),index=[]
const resource=(crate,file)=>read(join(dirname(meta.packages.find(p=>p.name===crate).manifest_path),file))
const licenses=dir=>readdirSync(dir,{withFileTypes:true}).filter(e=>e.isFile() &&
  /^(?:licen[sc]e|notice|copyright|copying|unlicense)($|[-._])/i.test(e.name)).map(e=>read(join(dir,e.name)))
function add(name,id,url,files){
  assert(id && files.length && files.every(Boolean),'Check license for '+name)
  const refs=files.map(body=>{
    if(!texts.has(body))texts.set(body,texts.size+1)
    return '['+texts.get(body)+']'
  })
  index.push(name+'  ('+id+')  '+refs.join(' ')+'\n'+url)
}
for(const p of pkgs){
  const files=licenses(dirname(p.manifest_path))
  const name=p.name+' '+p.version
  let url='https://crates.io/api/v1/crates/'+p.name+'/'+p.version+'/download'
  if(!files.length){
    if(p.license?.includes('Apache-2.0') && !p.license.includes(' AND '))files.push(resource('anyhow','LICENSE-APACHE'))
    else if(p.license==='MPL-2.0')files.push(resource('cssparser','LICENSE'))
    else if(p.license==='CC0-1.0')files.push(resource('dunce','LICENSE'))
    else if(name==='alloc-stdlib 0.3.0')files.push(resource('alloc-no-stdlib','LICENSE'))
    else if(p.license==='MIT'){
      const authors={
        'block 0.1.6':'Steven Sheldon','malloc_buf 0.0.6':'2020 Steven Sheldon',
        'objc2 0.6.5':'Mads Marquart and the objc2 contributors',
        'objc2-encode 4.1.0':'Mads Marquart and the objc2 contributors',
        'block2 0.6.2':'Mads Marquart and the objc2 contributors',
        'objc2-foundation 0.3.2':'The objc2 contributors'
      }
      assert(authors[name],'Check attribution for '+name)
      files.push(resource('objc','LICENSE.txt').replace('Copyright (c) Steven Sheldon','Copyright (c) '+authors[name]))
      url+='\n'+p.repository
    }
  }
  add(name,p.license,url,files)
}
for(const [folder,p] of Object.entries(JSON.parse(read('package-lock.json')).packages)){
  if(!folder || p.dev)continue
  assert(/^node_modules\/(?:@[\w.-]+\/)?[\w.-]+$/.test(folder))
  add(folder.slice(13)+' '+p.version,p.license,p.resolved,licenses(folder))
}
const vite=JSON.parse(read('node_modules/vite/package.json'))
add('Vite modulepreload helper '+vite.version,'MIT','https://www.npmjs.com/package/vite/v/'+vite.version,
    [read('node_modules/vite/LICENSE.md').split('\n# Licenses of bundled dependencies')[0]])
console.log(['M3WE · macOS arm64 · Third-party software',
  'Source archives for the unmodified components, including MPL-2.0 packages, are linked below.',
  'Slang compiler 2026.24.2 · https://github.com/shader-slang/slang/releases/tag/v2026.24.2',
  'The editor includes Slang. See M3WE.app/Contents/Resources/Slang for licenses and attributions.',
  ...index.sort(),...[...texts].map(([body,id])=>'['+id+']\n'+body)].join('\n\n'))
