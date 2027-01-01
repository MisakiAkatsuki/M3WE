// Numerical checks on generated DDS inputs in a dedicated empty folder.
// Only the shaders below are trusted. There is no media export.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import assert from "node:assert/strict";

const [binary, input, folder] = process.argv.slice(2);
if (!folder) throw Error("node check-mme-dds.mjs M3WE PROJECT NEW_WORK_DIR");
const dir = resolve(folder);
if (!existsSync(dir)) mkdirSync(dir, { recursive: true });
assert.deepEqual(readdirSync(dir), [], "select an empty directory");

function dds(name, fields, data) {
    const header = Buffer.alloc(fields[128] ? 148 : 128);
    header.write("DDS ");
    const base = {4:124, 8:0x1007, 12:1, 16:1, 28:1, 76:32, 80:4, 108:0x1000};
    if (fields[128]) Object.assign(base, {84:0x30315844, 132:3, 140:1});
    for (const [i, v] of Object.entries({...base, ...fields})) header.writeUInt32LE(v, Number(i));
    writeFileSync(join(dir, name+".dds"), Buffer.concat([header,Buffer.from(data)]), {flag:"wx"});
}
function floats(...values) {
    const bytes = Buffer.alloc(values.length*4);
    values.forEach((v,i) => bytes.writeFloatLE(v,i*4));
    return bytes;
}

let dims;
const results = {};
function check(name, maps, tests) {
    const path = join(dir, name+".fx");
    const declarations = maps.map(([resource,type="2D",levels=1]) => `
texture${type} ${resource}Map <string ResourceName="${resource}.dds"; string Format="D3DFMT_A8R8G8B8"; int MipLevels=${levels};>;
sampler${type} ${resource}S=sampler_state{Texture=<${resource}Map>;MinFilter=Point;MagFilter=Point;MipFilter=Point;};`).join("\n");
    writeFileSync(path, `
float Script:STANDARDSGLOBAL<string ScriptClass="scene"; string ScriptOrder="postprocess";> = 0.8;
texture source:RENDERCOLORTARGET;
${declarations}
float4 VS(float4 p:POSITION):POSITION{return p;}
float4 PS():COLOR0{
    bool valid = ${tests.join(" &&\n        ")};
    return valid ? float4(0,1,0,1) : float4(1,0,0,1);
}
technique Show<string Script="RenderColorTarget0=source;ScriptExternal=Color;RenderColorTarget0=;Pass=P;";>{
    pass P<string Script="Draw=Buffer;";>{
        AlphaBlendEnable=false; CullMode=None;
        VertexShader=compile vs_3_0 VS();
        PixelShader=compile ps_3_0 PS();
    }
}`, {flag:"wx"});
    const args = ["--mme-check", resolve(input), "--fx", path, "--frame", "30", "--trust-fx"];
    const { stdout, stderr, status, error } = spawnSync(resolve(binary), args, {
        windowsHide:true, encoding:"utf8", timeout:180000
    });
    if (error) throw error;
    if (status !== 0) throw Error(name + " " + stderr + stdout);
    const r = JSON.parse(stdout);
    assert.ok(r.ok && r.authorized && r.applied && r.status === "rendered", name);
    assert.deepEqual(r.programs[0].skippedTechniques, []);
    dims ??= [r.width,r.height];
    assert.deepEqual([r.width,r.height], dims);
    const green = Buffer.alloc(r.width*r.height*4,Buffer.from([0,255,0,255]));
    assert.equal(r.rgbaSha256,createHash("sha256").update(green).digest("hex"),name);
    results[name] = r.rgbaSha256;
}

// The annotation deliberately conflicts with the file. Luminance, alpha,
// and single red must remain distinct. A single U16 step must survive.
dds("lum", {80:0x20000,88:8,92:255}, [61]);
dds("opacity", {80:2,88:8,104:255}, [73]);
dds("redOnly", {128:61}, [83]);
dds("wide", {84:36}, [1,0,0,128,255,255,0,0]);
dds("hdr", {128:2}, floats(-2,3.5,0.25,2));
dds("snorm", {84:110}, [0,128,0,0,255,127,0,0]);
const sample = name => "tex2Dlod("+name+"S,float4(.5,.5,0,0))";
check("channels", [["lum"],["opacity"],["redOnly"],["wide"],["hdr"],["snorm"]], [
    "all(abs("+sample("lum")+"*255-float4(61,61,61,255))<0.01)",
    "all(abs("+sample("opacity")+"*255-float4(0,0,0,73))<0.01)",
    "all(abs("+sample("redOnly")+"*255-float4(83,0,0,255))<0.01)",
    "abs("+sample("wide")+".r*65535-1)<0.01",
    "abs("+sample("wide")+".g-0.5)<0.0001",
    "all("+sample("hdr")+"==float4(-2,3.5,0.25,2))",
    "all("+sample("snorm")+"==float4(-1,0,1,0))",
]);

// One mip chain per face. Deliberately use different values in the
// supplied mips, in generated mips and in padding at the end of each row.
const directions = [[1,0,0],[-1,0,0],[0,1,0],[0,-1,0],[0,0,1],[0,0,-1]];
dds("faces", {8:0x2100f,12:2,16:2,20:12,28:2,84:114,108:0x401008,112:0xfe00},
    floats(...directions.flatMap((_,i)=>[i,i,99,i,i,99,-i-2])));
dds("volume", {8:0x82100f,20:8,24:2,28:2,108:0x401008,112:0x200000,128:41,132:4},
    floats(-3,99,7,99,-9));
dds("down", {16:2,84:111}, [0,0xc0,0,0x48]); // half -2 and 8
check("subresources", [["faces","CUBE",2],["volume","3D",2],["down","2D",2]], [
    ...directions.flatMap((d,i)=>[0,1].map(lod=>
        "texCUBElod(facesS,float4("+d+","+lod+")).r=="+(lod ? -i-2 : i))),
    "tex3Dlod(volumeS,float4(.5,.5,.25,0)).r==-3",
    "tex3Dlod(volumeS,float4(.5,.5,.75,0)).r==7",
    "tex3Dlod(volumeS,float4(.5,.5,.5,1)).r==-9",
    "all(tex2Dlod(downS,float4(.5,.5,0,1))==float4(3,1,1,1))",
    "all(texCUBElod(facesS,float4(1,0,0,0)).gba==float3(1,1,1))",
    "all(tex3Dlod(volumeS,float4(.5,.5,.25,0)).gba==float3(0,0,1))",
]);
console.log(JSON.stringify({dims,results}));
