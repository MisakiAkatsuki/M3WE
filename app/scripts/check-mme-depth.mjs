// Numeric API checks. Supply a private empty working directory. Only these
// generated shaders are trusted. This command does not save or play media.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import assert from "node:assert/strict";

const [binary, input, folder] = process.argv.slice(2);
if (!folder) throw Error("node check-mme-depth.mjs M3WE PROJECT NEW_WORK_DIR");
const dir = resolve(folder);
if (!existsSync(dir)) mkdirSync(dir, { recursive: true });
assert.deepEqual(readdirSync(dir), [], "select an empty directory");
const shader = (name, text) => {
    const file = join(dir, name + ".fx");
    writeFileSync(file, text, { flag: "wx" });
    return file;
};
let dims;
const results = {};
function check(name, file, more = [], frame = 30) {
    const args = ["--mme-check", resolve(input), "--fx", file, ...more, "--frame", String(frame), "--trust-fx"];
    const { stdout, stderr, status, error } = spawnSync(resolve(binary), args, { windowsHide:true, encoding:"utf8", timeout:180000 });
    if (error) throw error;
    if (status !== 0) throw Error(name + " " + stderr + stdout);
    const r = JSON.parse(stdout);
    assert.ok(r.ok && r.authorized && r.applied && r.status === "rendered", name);
    dims ??= [r.width,r.height];
    assert.deepEqual([r.width,r.height], dims);
    const digest = r.rgbaSha256;
    assert.match(digest,/^[a-f0-9]{64}$/);
    results[name] = digest;
    return r;
}
function solid(rgb) {
    return createHash("sha256").update(Buffer.alloc(dims[0]*dims[1]*4, Buffer.from([...rgb,255]))).digest("hex");
}

// Small independent targets share a single final pass. Check a write and a
// read at the centre of each, including a deliberately failing comparison.
const cases = [
    ["",8], ["D16",0], ["D16_LOCKABLE",0], ["D24X8",0],
    ["D24S8",8], ["D24X4S4",4], ["D15S1",1], ["D24FS8",8],
    ["D32",0], ["D32F_LOCKABLE",0], ["D32_LOCKABLE",0], ["S8_LOCKABLE",8]
];
const decl=[], cmds=[], passes=[], expected=[];
function draw(name,vs,ps,state) {
    cmds.push("Pass="+name+";");
    passes.push('pass '+name+'<string Script="Draw=Buffer;";>{CullMode=None;AlphaBlendEnable=false;'+state+
        'VertexShader=compile vs_3_0 '+vs+'(); PixelShader=compile ps_3_0 '+ps+'();}');
}
cases.forEach(([name,bits],i)=>{
    const attr=name ? 'string Format="'+["D3DFMT_","","FMT_"][i%3]+name+'";' : "";
    decl.push('texture2D d'+i+':RENDERDEPTHSTENCILTARGET<int2 Dimensions={8,8};'+attr+'>;',
        'texture2D c'+i+':RENDERCOLORTARGET<int2 Dimensions={8,8};>;',
        'sampler2D s'+i+'=sampler_state{Texture=<c'+i+'>;MinFilter=Point;MagFilter=Point;MipFilter=Point;};');
    cmds.push('RenderColorTarget0=c'+i+';RenderDepthStencilTarget=d'+i+';ClearSetDepth='+(name==='D24FS8'?'0.5':'0.25')+';Clear=Depth;Clear=Color;');
    const mark=bits ? 'StencilEnable=true;StencilRef=31;StencilPass=Replace;' : '';
    const test=bits ? 'StencilEnable=true;StencilFunc=Equal;StencilRef='+(31 & (2**bits-1))+';' : '';
    const stencilOnly=name==="S8_LOCKABLE";
    const low=name==="D15S1", fp=name==="D24FS8";
    draw("Write"+i,low?"Quarter":"VsNear",fp?"WithDepth":"Red",
         (stencilOnly?"ZEnable=false;":"ZEnable=true;ZFunc="+(low?"Equal":"Less")+";ZWriteEnable=true;")+mark);
    draw("Verify"+i,low?"AlmostQuarter":fp?"AlmostThreeEighths":"VsNear","Green",
         (stencilOnly?"ZEnable=false;":"ZEnable=true;ZFunc=Equal;ZWriteEnable=false;")+test);
    draw("Reject"+i,"VsFar","Blue",stencilOnly?"ZEnable=false;StencilEnable=true;StencilRef=15;StencilFunc=Equal;":
        "ZEnable=true;ZWriteEnable=false;ZFunc=LessEqual;");
    expected.push('all(tex2Dlod(s'+i+',float4(.5,.5,0,0))==float4(0,1,0,1))');
});
cmds.push("RenderColorTarget0=;RenderDepthStencilTarget=;");
draw("Check","VsNear","ReadResult","ZEnable=false;");
const source = [
    'float Script:STANDARDSGLOBAL<string ScriptClass="scene"; string ScriptOrder="postprocess";> = 0.8;',
    'texture source:RENDERCOLORTARGET;', ...decl,
    'float4 VsNear(float4 v:POSITION):POSITION{return float4(v.xy,.125,1);}',
    'float4 VsFar(float4 v:POSITION):POSITION{return float4(v.xy,.875,1);}',
    'float4 Quarter(float4 v:POSITION):POSITION{return float4(v.xy,.25,1);}',
    'float4 AlmostQuarter(float4 v:POSITION):POSITION{return float4(v.xy,.249995,1);}',
    'float4 AlmostThreeEighths(float4 v:POSITION):POSITION{return float4(v.xy,.37500006,1);}',
    'float4 Red():COLOR0{return float4(1,0,0,1);}',
    'float4 Green():COLOR0{return float4(0,1,0,1);}',
    'float4 Blue():COLOR0{return float4(0,0,1,1);}',
    'struct Pixel { float4 tint:COLOR0; float z:DEPTH; };',
    'Pixel WithDepth(){ Pixel o; o.tint=float4(1,0,0,1);o.z=.375;return o; }',
    'float4 ReadResult():COLOR0{return ('+expected.join(' && ')+')?float4(0,1,0,1):float4(1,0,0,1);}',
    'technique T<string Script="RenderColorTarget0=source;ScriptExternal=Color;"',
    ...cmds.map(c=>'"'+c+'"'), ';> {', ...passes, '}'
].join('\n');
const result = check("depth",shader("depth",source));
const prog=result.programs[0];
assert.deepEqual(prog.skippedTechniques,[]);
assert.equal(prog.passCount,passes.length);
for(const [i,[name,bits]] of cases.entries()){
    const d=prog.depthTargets.find(d=>d.name==='d'+i);
    assert.equal(d.requested,name||"D24S8");
    assert.equal(d.stencilBits,bits);
}
assert.equal(result.rgbaSha256,solid([0,255,0]));
console.log(JSON.stringify({dims,results}));
