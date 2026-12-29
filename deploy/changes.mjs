// Keep a single bilingual entry per release. GitHub is grouped by Japan date;
// the editor selects a range based on the version it is actually running.
import assert from 'node:assert/strict'
import {calendar} from './calendar.mjs'

const firstPublic=calendar('20261227',2)
export const manifestLimit=256*1024 // MANIFEST_LIMIT in desktop/updates.rs

function labelInfo(label){
  const [day,build]=label.split('.')
  const info=calendar(day,build)
  assert.equal(info.label,label)
  return info
}

export function publishedChanges(markdown,label){
  const target=labelInfo(label)
  const rows=[]
  const seen=new Set()
  for(const section of markdown.replaceAll('\r\n','\n').split(/^## /m).slice(1)){
    const key=section.split('\n',1)[0].trim()
    const {date,build,version}=labelInfo(key)
    if(date<firstPublic.date || (date===firstPublic.date && build<firstPublic.build))continue
    if(date>target.date || (date===target.date && build>target.build))continue
    assert(!seen.has(key),'Duplicate release '+key)
    seen.add(key)
    const parts=section.slice(section.indexOf('\n')).trim().split(/^### /m)
    assert(parts.length===3 && !parts[0] && parts[1].startsWith('日本語\n') &&
      parts[2].startsWith('English\n'),'Expected Japanese and English for '+key)
    const [ja,en]=parts.slice(1).map(s=>s.slice(s.indexOf('\n')).trim())
    assert(ja && en,'Missing translations for '+key)
    rows.push({date,build,version,ja,en})
  }
  assert(seen.has(label),'Missing release notes for '+label)
  return rows.sort((a,b)=>b.date.localeCompare(a.date)||b.build-a.build)
}

const formatted=({date,build})=>[date.slice(0,4),date.slice(4,6),date.slice(6),build].join('.')
const bilingual=(ja,en)=>'### 日本語\n\n'+ja+'\n\n### English\n\n'+en

export function dailyNotes(rows){
  const day=rows.filter(r=>r.date===rows[0].date)
  const section=lang=>day.map(r=>'#### '+formatted(r)+'\n\n'+r[lang]).join('\n\n')
  return bilingual(section('ja'),section('en'))
}

// Old clients read only notes and cut it at 5,000 characters, before picking
// a language. Keep both languages intact even for a very long single release.
export function compatibleNotes(row){
  const text=bilingual(row.ja,row.en)
  if(text.length<=5000)return text
  const link='https://github.com/MisakiAkatsuki/M3WE/releases/tag/v'+row.date+'.'+row.build
  return bilingual('M3WE '+formatted(row)+' の更新内容は GitHub でご確認ください。\n'+link,
    'See GitHub for the full M3WE '+formatted(row)+' release notes.\n'+link)
}

// Never split a version or exceed the update manifest limit on older clients.
// The first omitted release has its own versioned latest.json on GitHub.
export function historyPage(rows){
  const history=[]
  let remaining=manifestLimit-32*1024 // legacy notes, platform signatures, URLs and date
  for(const {version,ja,en} of rows){
    const entry={version,ja,en}
    remaining-=Buffer.byteLength(JSON.stringify(entry))+1
    if(remaining<0){
      assert(history.length,'One release exceeds the update history size limit')
      return {history,historyBefore:version}
    }
    history.push(entry)
  }
  return {history}
}
