// Keep saved shortcut identifiers and Windows shortcuts unchanged. Only the
// modifier used for interaction and the label seen by the user are platform-specific.
export const isMac = /^Mac/.test(navigator.platform)
export const commandKey = (e: {ctrlKey:boolean,metaKey?:boolean}) =>
  e.ctrlKey || (isMac && !!e.metaKey)

export function platformLabel(text:string) {
  if (!isMac) return text
  return text.replace(/Ctrl[+＋]Shift[+＋]Tab/g,'⌃⇧Tab').replace(/Ctrl[+＋]Tab/g,'⌃Tab')
    .replace(/Ctrl[+＋]Y\b/g,'⇧⌘Z').replace(/Ctrl[+＋]M\b/g,'⌘R')
    .replace(/Ctrl[+＋]Space\b/g,'⇧T').replace(/Alt[+＋]F4\b/g,'⌘Q')
    .replace(/Shift[+＋]Alt[+＋]/g,'⌥⇧').replace(/Shift[+＋]Tab\b/g,'⇧Tab')
    .replace(/Ctrl[+＋]Shift[+＋]/g,'⇧⌘').replace(/Ctrl[+＋]Alt[+＋]/g,'⌥⌘')
    .replace(/Ctrl[+＋]/g,'⌘').replace(/Alt[+＋]/g,'⌥').replace(/Shift[+＋]/g,'⇧')
    .replace(/Ctrl(?=キー|を押|を使|で| |と)/g,'⌘')
}

export function shortcutName(key:string){
  return platformLabel(key).replace(/Arrow(Left|Right|Up|Down)/g,(_,k:string)=>({Left:'←',Right:'→',Up:'↑',Down:'↓'}[k]??k))
}

// Assistive technology expects key names, not the glyphs shown in the menu.
export function shortcutKeys(key:string){
  return platformLabel(key).replaceAll('Ctrl+','Control+').replaceAll('⌃','Control+')
    .replaceAll('⇧','Shift+').replaceAll('⌘','Meta+').replaceAll('⌥','Alt+')
}

export function shortcutSearch(key:string){
  const keys=shortcutKeys(key)
  return [key,shortcutName(key),keys,keys.replace('Meta+','Cmd+'),keys.replace('Meta+','Command+').replace('Alt+','Option+')].join(' ')
}
