// Run from a terminal with a trusted, local MME test project. No editor, sockets or writes.
// node scripts/check-mme.mjs /path/to/M3WE /path/to/Stack.m3we 30 --trust-fx
import { strict as assert } from "node:assert"
import { spawn, spawnSync } from "node:child_process"
import { once } from "node:events"
import { createInterface } from "node:readline"
import { resolve } from "node:path"

const [binary, filename, frameArg, trust, first] = process.argv.slice(2)
assert(binary && filename && Number.isSafeInteger(Number(frameArg)) && trust === "--trust-fx",
  "Expected M3WE-executable trusted-project frame --trust-fx")
const exe = resolve(binary)
const project = resolve(filename)
const frame = Number(frameArg)
const range = first === undefined ? {} : {fromFrame:Number(first)}
if (first !== undefined) assert(Number.isSafeInteger(range.fromFrame) && range.fromFrame >= 0 && range.fromFrame <= frame)
function cli(...flags) {
  const result = spawnSync(exe, ["--mme-check", project, ...flags], {
    windowsHide: true, encoding: "utf8", timeout: 120_000,
  })
  if(result.error) throw result.error
  const report = JSON.parse(result.stdout)
  assert.equal(result.status, report.ok ? 0 : 1, result.stderr)
  return report
}
const pending=cli()
assert.equal(pending.status, "permission_required")
assert.equal(cli("--frame",frameArg).error.stage,"permission")
const active=cli("--frame",frameArg,"--compare",trust,...(first===undefined?[]:["--from",first]))
assert(active.ok, JSON.stringify(active.error))
assert.equal(active.status, "rendered")
assert.equal(active.programs.length, pending.layers.length)
assert.equal(active.fromFrame,range.fromFrame)
async function session(authorized) {
  const server=spawn(exe, ["--mcp","--project",project,...(authorized ? [trust]:[])],
    { windowsHide:true, stdio:["pipe","pipe","inherit"],timeout:120_000 })
  const done=once(server,"close")
  const lines=createInterface({input:server.stdout,crlfDelay:Infinity})[Symbol.asyncIterator]()
  let id=0
  async function rpc(method,params={}) {
    server.stdin.write(JSON.stringify({jsonrpc:"2.0",id:++id,method,params})+"\n")
    const msg=await lines.next()
    assert(!msg.done, "Unexpected end of MCP stream")
    const reply=JSON.parse(msg.value)
    assert.equal(reply.id,id)
    return reply
  }
  try{
    const init=await rpc("initialize",{protocolVersion:"2025-11-25",capabilities:{},clientInfo:{name:"M3WE-check",version:"1"}})
    assert.equal(init.result.serverInfo.name,"M3WE")
    server.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
    const {tools}=(await rpc("tools/list")).result
    assert.deepEqual(tools.map(t=>t.name).sort(),["inspect_mme","list_projects","preview_mme"])
    assert(tools.every(t=>t.annotations.readOnlyHint))
    const call=(name,args)=>rpc("tools/call",{name,arguments:args})
    const projectId=(await call("list_projects",{})).result.structuredContent.activeProjectId
    assert.equal((await call("start_render",{projectId})).error.code,-32602)
    const inspect=(await call("inspect_mme",{projectId})).result.structuredContent
    assert.deepEqual(inspect.layers,pending.layers)
    assert.equal(inspect.authorized,authorized)
    assert((await call("preview_mme",{projectId,frame,trust:true})).result.isError)
    assert((await call("preview_mme",{projectId:"not-selected",frame})).result.isError)
    if(first!==undefined)assert((await call("preview_mme",{projectId,frame,fromFrame:frame+1})).result.isError)
    const result=(await call("preview_mme",{projectId,frame,...range,mode:"compare",maxEdge:480})).result
    if(!authorized){ assert(result.isError); return }
    assert(!result.isError,result.content[0].text)
    const data=result.structuredContent
    assert.equal(data.fromFrame,range.fromFrame)
    assert.equal(data.rgbaSha256,active.rgbaSha256)
    assert.deepEqual(data.difference,active.difference)
    assert.deepEqual(data.previews.map(p=>p.kind),["before","after"])
    assert.equal(result.content.length,3)
    for (const image of result.content.slice(1)) {
      const bytes=Buffer.from(image.data,"base64")
      assert.equal(bytes.toString("hex",0,8),"89504e470d0a1a0a")
      assert(Math.max(bytes.readUInt32BE(16),bytes.readUInt32BE(20))<=480)
    }
    const plain=(await call("preview_mme",{projectId,frame,...range,mode:"bypass",maxEdge:480})).result
    assert.equal(plain.structuredContent.applied,false)
    assert.equal(plain.content[1].data,result.content[1].data)
  } finally {
    server.stdin.end()
    const [status]=await done
    assert.equal(status,0)
  }
}
await session(false)
await session(true)
console.log(JSON.stringify({ok:true,frame,device:active.device,layers:active.layers,
  passes:active.programs.map(p=>p.passCount),difference:active.difference,rgbaSha256:active.rgbaSha256}))
