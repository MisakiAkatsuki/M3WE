// Put all four geometry passes in their own screen bands so that one
// successful draw cannot hide a missing pass. Sample the fifth (zplot)
// through the self-shadow texture bound by the host.
float4x4 WVP : WORLDVIEWPROJECTION;
float4x4 lightWVP : WORLDVIEWPROJECTION <string Object="Light";>;
sampler2D shadowSample : register(s0);
struct V { float4 p : POSITION; float4 light : TEXCOORD0; };
V vertexBand(float4 p:POSITION, uniform float offset) {
    V v;
    v.p = mul(p,WVP);
    v.p.x = v.p.x * 0.25 + v.p.w * offset;
    v.light = mul(p,lightWVP);
    return v;
}
float4 lightVertex(float4 p:POSITION):POSITION {return mul(p,lightWVP);}
float4 plotColor():COLOR0 {return float4(0.25,0,0,1);}
float4 objectColor():COLOR0 {return float4(1,0,0,1);}
float4 litColor(V v):COLOR0 {
    float2 uv = v.light.xy/v.light.w * float2(0.5,-0.5) + 0.5;
    return float4(tex2D(shadowSample,uv).r,1,0,1);
}
float4 groundColor():COLOR0 {return float4(0,0,1,1);}
float4 edgeColor():COLOR0 {return float4(1,0,1,1);}
technique Surface<string MMDPass="object";>{
    pass Body { CullMode=None; AlphaBlendEnable=false; VertexShader=compile vs_3_0 vertexBand(-0.75); PixelShader=compile ps_3_0 objectColor(); }
}
technique Illumination<string MMDPass="object_ss";>{
    pass Lit { CullMode=None; AlphaBlendEnable=false; VertexShader=compile vs_3_0 vertexBand(-0.25); PixelShader=compile ps_3_0 litColor(); }
}
technique Depth<string MMDPass="zplot";>{
    pass Plot { CullMode=None; AlphaBlendEnable=false; VertexShader=compile vs_3_0 lightVertex(); PixelShader=compile ps_3_0 plotColor(); }
}
technique Floor<string MMDPass="shadow";>{
    pass Ground { CullMode=None; AlphaBlendEnable=false; VertexShader=compile vs_3_0 vertexBand(0.25); PixelShader=compile ps_3_0 groundColor(); }
}
technique Outline<string MMDPass="edge";>{
    pass Stroke { CullMode=None; AlphaBlendEnable=false; VertexShader=compile vs_3_0 vertexBand(0.75); PixelShader=compile ps_3_0 edgeColor(); }
}
