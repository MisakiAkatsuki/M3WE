// Chromium can finish composition before the final keydown reaches the application.
// A process key (229) still belongs to the input method.
export function composing(event:KeyboardEvent|{nativeEvent:KeyboardEvent}) {
  const key='nativeEvent' in event?event.nativeEvent:event
  return key.isComposing||key.keyCode===229
}

export function editingText(target:EventTarget|null) {
  return target instanceof HTMLInputElement||target instanceof HTMLSelectElement||
    target instanceof HTMLTextAreaElement||(target instanceof HTMLElement&&target.isContentEditable)
}
