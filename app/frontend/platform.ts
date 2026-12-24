// Keep saved shortcut identifiers and Windows shortcuts unchanged. Only the
// modifier used for interaction and the label seen by the user are platform-specific.
export const isMac = /^Mac/.test(navigator.platform)
export const commandKey = (e: {ctrlKey:boolean,metaKey?:boolean}) =>
  e.ctrlKey || (isMac && !!e.metaKey)

export function platformLabel(text:string) {
  if (!isMac) return text
  return text.replace(/Ctrl[+＋]Shift[+＋]Tab/g,'⌃⇧Tab').replace(/Ctrl[+＋]Tab/g,'⌃Tab')
    .replace(/Ctrl[+＋]Y\b/g,'⇧⌘Z').replace(/Ctrl[+＋]M\b/g,'⌘R')
    .replace(/Ctrl[+＋]Shift[+＋]/g,'⇧⌘').replace(/Ctrl[+＋]Alt[+＋]/g,'⌥⌘')
    .replace(/Ctrl[+＋]/g,'⌘').replace(/Alt[+＋]/g,'⌥')
    .replace(/Ctrl(?=キー|を押|を使|で| |と)/g,'⌘')
}
