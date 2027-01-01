// Produce an offline, source-linked inventory for the local Windows build.
import fs from 'node:fs'
import path from 'node:path'
import {createHash} from 'node:crypto'
import {execFileSync} from 'node:child_process'
import {fileURLToPath} from 'node:url'
process.chdir(fileURLToPath(new URL('../app/',import.meta.url)))
const read=file=>fs.readFileSync(file,'utf8').replaceAll('\r\n','\n')
const fail=message=>{throw Error(message)}

const dependencies=(manifest,...args)=>execFileSync('cargo',['tree','--manifest-path',manifest,...args,'--locked','--offline','--target','x86_64-pc-windows-msvc','-e','normal','--prefix','none','--format','{p}|{l}|{r}'],{encoding:'utf8'}).trim().split(/\r?\n/)
const list=[...dependencies('Cargo.toml','--features','mme-runtime'),...dependencies('../plugins/explorer/Cargo.toml').slice(1)]
const cargo=path.join(process.env.CARGO_HOME??path.join(process.env.USERPROFILE,'.cargo'),'registry','src','index.crates.io-1949cf8c6b5b557f')
const checksums=new Map()
for(const dir of ['.','../plugins/explorer'])for(const section of read(path.join(dir,'Cargo.lock')).split('[[package]]').slice(1)){
  const fields=Object.fromEntries([...section.matchAll(/^(name|version|checksum) = "([^"]+)"$/gm)].map(m=>[m[1],m[2]]))
  if(fields.checksum)checksums.set(fields.name+'-'+fields.version,fields.checksum)
}
const license=/^(?:licen[sc]e|notice|copyright|copying|unlicense)(?:$|[-._])/i
function texts(folder){
  if(/old/i.test(path.basename(folder)))fail('対象外のフォルダーです')
  return fs.readdirSync(folder,{withFileTypes:true}).filter(entry=>entry.isFile()&&license.test(entry.name))
    .sort((a,b)=>a.name<b.name?-1:a.name>b.name?1:0)
    .map(entry=>[entry.name,read(path.join(folder,entry.name))])
}
const common=(key,file)=>read(path.join(cargo,key,file))
const apache=common('anyhow-1.0.105','LICENSE-APACHE')
const mpl=common('cssparser-0.38.0','LICENSE')
const cc0=common('dunce-1.0.5','LICENSE')
const zlib=common('bytemuck-1.25.2','LICENSE-ZLIB').replace(/^Copyright[^\n]*\n+/,'')
const mit=read('node_modules/react/LICENSE').replace(/^Copyright[^\n]*$/m,'Copyright (c) 2021 Bill Avery')
if(!mit.includes('2021 Bill Avery'))fail('MIT ライセンスの出典を確認してください')
const upstream={
 'webview2-com-0.39.1':['wravery/webview2-rs','edc2caf886175ccaebe86078c9cfe1ae2a187328',mit],
 'webview2-com-sys-0.39.1':['wravery/webview2-rs','edc2caf886175ccaebe86078c9cfe1ae2a187328',mit],
 'webview2-com-macros-0.8.1':['wravery/webview2-rs','dffa41a8a46d3f5565eefbff2de57d38d399f158',mit],
 'alloc-stdlib-0.3.0':['dropbox/rust-alloc-no-stdlib','0a81fd6928ea3b33c8cd484aa4575d50ffb98012',common('alloc-no-stdlib-3.0.0','LICENSE')],
}
const sources=new Map(),notices=new Map()
function entry(kind,key,version,rights,home,checksum,files,fallback){
  if(!files.length||!rights||!checksum)fail('依存関係の資料が不足しています '+key+' '+version)
  const refs=files.map(([label,body])=>{
    const content=body.trim()
    if(!content)fail('ライセンスが空です '+key+' '+label)
    if(!notices.has(content))notices.set(content,{id:notices.size+1,refs:[]})
    const record=notices.get(content)
    record.refs.push(key+' '+version)
    return [label,record.id]
  })
  sources.set(kind+' '+key+' '+version,{kind,key,version,rights,home,checksum,refs,fallback})
}
// Number notices consistently even when Cargo visits the same dependencies
// in a different order, e.g. after adding dependencies for another platform.
for(const row of [...new Set(list.slice(1).map(s=>s.replace(/ \(\*\)$/,'')))].sort()){
  const [pkg,rights]=row.split('|')
  const [name,tag]=pkg.split(' ')
  const version=tag.slice(1),key=name+'-'+version
  if(sources.has('Rust '+name+' '+version))continue
  let files=/old/i.test(key)?[]:texts(path.join(cargo,key)),fallback=''
  if(!files.length){
    if(upstream[key]){
      const [repo,sha,body]=upstream[key]
      if(JSON.parse(common(key,'.cargo_vcs_info.json')).git.sha1!==sha)fail('出典のリビジョンが変わりました '+key)
      fallback='https://github.com/'+repo+'/blob/'+sha+'/LICENSE'
      files=[['開発元の表記',body]]
    }else if(rights.includes('Apache-2.0')&&!rights.includes(' AND ')){
      fallback='https://www.apache.org/licenses/LICENSE-2.0'
      files=[['Apache-2.0 共通原文',apache]]
    }else if(rights==='MPL-2.0'){
      fallback='https://www.mozilla.org/en-US/MPL/2.0/'
      files=[['MPL-2.0 共通原文',mpl]]
    }else if(rights==='CC0-1.0'){
      fallback='https://creativecommons.org/publicdomain/zero/1.0/legalcode'
      files=[['CC0-1.0 共通原文',cc0]]
    }else if(rights==='Zlib'){
      fallback='https://www.zlib.net/zlib_license.html'
      files=[['Zlib 共通原文',zlib]]
    }
  }
  entry('Rust',name,version,rights,'https://crates.io/api/v1/crates/'+name+'/'+version+'/download',checksums.get(key),files,fallback)
}
for(const [folder,item] of Object.entries(JSON.parse(read('package-lock.json')).packages)){
  if(!folder||item.dev)continue
  if(!/^node_modules\/(?:@[\w.-]+\/)?[\w.-]+$/.test(folder)||/old/i.test(folder))fail('パッケージ名を確認してください')
  const name=folder.slice('node_modules/'.length)
  if(!item.resolved.startsWith('https://registry.npmjs.org/'))fail('取得先が変わりました '+name)
  entry('JS',name,item.version,item.license,item.resolved,item.integrity,texts(folder),'')
}
// Vite is a dev dependency but injects this helper into the generated application.
const vite=JSON.parse(read('package-lock.json')).packages['node_modules/vite']
const viteMeta=JSON.parse(read('node_modules/vite/package.json'))
const viteLicense=read('node_modules/vite/LICENSE.md').split('\n# Licenses of bundled dependencies')[0]
if(vite.version!==viteMeta.version||vite.license!=='MIT'||!viteLicense.includes('Vite contributors')||
   !viteLicense.includes('Permission is hereby granted')||!vite.resolved.startsWith('https://registry.npmjs.org/vite/'))fail('Vite の表示条件を再確認してください')
entry('Helper','vite',vite.version,vite.license,vite.resolved,vite.integrity,
  [['LICENSE.md (core, modulepreload helper)',viteLicense]],'')
const data=[...sources.values()].sort((a,b)=>a.key.localeCompare(b.key,'en')||a.version.localeCompare(b.version,'en'))
const count=k=>data.filter(n=>n.kind===k).length
// The MSVC build links the loader in addition to the Rust bindings.
// Refuse to reuse the license record if the actual loader changes.
// The original WebView2 distribution texts are kept verbatim in the notices.
const loader=read('../THIRD_PARTY_NOTICES.txt').split('Microsoft WebView2 loader\n'+'='.repeat(72)+'\n').at(-1).trimEnd()
const binding=data.find(p=>p.key==='webview2-com-sys')
const loaderPath=path.join(cargo,binding.key+'-'+binding.version,'x64','WebView2LoaderStatic.lib')
const hash=createHash('sha256').update(fs.readFileSync(loaderPath)).digest('hex').toUpperCase()
if(!loader.includes('SHA-256 '+hash+'\n')||!loader.includes('\nNOTICE.txt\n'))fail('WebView2 Loader の原本と利用条件を確認してください')

const separator='='.repeat(72)
const plainFile='../THIRD_PARTY_NOTICES.txt'
const plain=[
  'M3WE — Third-party software (Windows x64, MSVC)',
  '',
  'The application source has its own LICENSE. The components listed below',
  'are subject to their respective terms. Versioned source links and checksums',
  'identify the packages used by this build. Identical texts are printed once.',
  'The list includes Cargo normal dependencies (including procedural macros),',
  'JavaScript runtime packages, the Vite modulepreload helper and the',
  'Microsoft WebView2 static loader.',
  'It does not cover user media, Windows, the separately installed WebView2',
  'Runtime or stand-alone development tools.',
  '',
  'Slang 2026.24.2 (slangc.exe, slang-compiler.dll, slang-glsl-module.dll)',
  'https://github.com/shader-slang/slang/releases/tag/v2026.24.2',
  'See Slang/LICENSE, Slang/LICENSES and Slang/third-party-notices in the',
  'installation directory for the complete license texts and acknowledgments.',
  '',
  'MPL 2.0 — Source code availability',
  'Source for the unmodified MPL-covered components is available directly',
  'from the following archives, under the Mozilla Public License 2.0.',
  ...data.filter(p=>p.rights==='MPL-2.0').map(p=>p.key+' '+p.version+'  '+p.home),
  '',
  separator, 'Package index',separator,
  ...data.map(({kind,key,version,rights,home,checksum,refs,fallback})=>[
    '',kind+'  '+key+' '+version+'  ('+rights+')',home,
    (kind==='Rust'?'SHA-256 ':'Integrity ')+checksum,
    refs.map(([label,id])=>'['+id+'] '+label).join('   '),
    ...(fallback?['Reference '+fallback]:[]),
  ].join('\n')),
  '', separator, 'Notices and license texts',separator,
  ...[...notices].map(([body,{id,refs}])=>'\n['+id+'] '+refs.join(', ')+'\n\n'+body+'\n'),
  separator, 'Microsoft WebView2 loader',separator,loader,'',
].join('\n')
if (read(plainFile)!==plain){
  if(process.argv.includes('--check')) fail('Run node deploy/notices.mjs after updating dependencies.')
  fs.writeFileSync(plainFile,plain)
}
console.log('Windows x64: '+count('Rust')+' Rust packages, '+count('JS')+' front-end packages, Vite runtime and WebView2 loader.')
