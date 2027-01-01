// D3D9 effect script. The expected columns, left to right, are
// red, blue, green and magenta, regardless of the input scene.
float Script : STANDARDSGLOBAL <
    string ScriptClass="scene";
    string ScriptOrder="postprocess";
    string Script="Technique=Technique?Columns:Fallback;";
> = 0.8;
texture source : RENDERCOLORTARGET;
texture bands : RENDERCOLORTARGET;
texture swatch : RENDERCOLORTARGET;
texture nearZ : RENDERDEPTHSTENCILTARGET;
texture farZ : RENDERDEPTHSTENCILTARGET;
sampler a = sampler_state {Texture=<bands>;};
sampler b = sampler_state {Texture=<swatch>;};
float2 resolution : VIEWPORTPIXELSIZE;
float4 black = {0,0,0,1};
float4 magenta = {1,0,1,1};
float nearDepth = 0.25;
float farDepth = 0.75;
int iterations = 2;
int idx;
struct Screen {float4 pos:POSITION; float2 uv:TEXCOORD0;};
Screen VS(float4 p:POSITION,float2 uv:TEXCOORD0,uniform float z){
    Screen v; v.pos=float4(p.xy,z,1);v.uv=uv+0.5/resolution;return v;
}
float4 green(float2 uv:TEXCOORD0):COLOR0{
    return float4(0,1,0,1);
}
float4 masked(float2 uv:TEXCOORD0):COLOR0{
    clip(0.5-uv.x);return float4(1,1,1,1);
}
float4 pick(float2 uv:TEXCOORD0):COLOR0{
    clip(0.125-abs(uv.x-(idx*0.25+0.125)));
    return idx==0 ? float4(1,0,0,1) : float4(0,0,1,1);
}
float4 show(float2 uv:TEXCOORD0):COLOR0{
    return uv.x<0.75?tex2D(a,uv):tex2D(b,uv);
}
technique Fallback <string Script="ScriptExternal=Color;Pass=Flat;";>{
    pass Flat <string Script="Draw=Buffer;";>{
        VertexShader=compile vs_3_0 VS(0);
        PixelShader=compile ps_3_0 green();
    }
}
technique Columns <
    string Script="RenderColorTarget=source;ScriptExternal=Color;"
        "RenderDepthStencilTarget=nearZ;ClearSetDepth=nearDepth;Clear=Depth;"
        "RenderDepthStencilTarget=farZ;ClearSetDepth=farDepth;Clear=Depth;"
        "RenderColorTarget0=bands;ClearSetColor=black;Clear=Color;"
        "Pass=Mask;LoopByCount=iterations;LoopGetIndex=idx;Pass=Tint;LoopEnd=;"
        "Pass=Rejected;Pass=Copy;";
> {
    pass Mask <string Script="RenderColorTarget=swatch;ClearSetColor=magenta;Clear=Color;RenderColorTarget=bands;Draw=Buffer;";>{
        StencilEnable=true;StencilRef=3;StencilFunc=ALWAYS;StencilPass=REPLACE;
        ZEnable=true;ZWriteEnable=true;ZFunc=LESS;
        VertexShader=compile vs_3_0 VS(0.5);
        PixelShader=compile ps_3_0 masked();
    }
    pass Tint <string Script="Draw=Buffer;";>{
        StencilEnable=true;StencilRef=3;StencilFunc=EQUAL;
        ZEnable=true;ZWriteEnable=false;ZFunc=EQUAL;
        VertexShader=compile vs_3_0 VS(0.5);
        PixelShader=compile ps_3_0 pick();
    }
    pass Rejected <string Script="RenderDepthStencilTarget=nearZ;Draw=Buffer;RenderDepthStencilTarget=farZ;Draw=Buffer;";>{
        ZEnable=true;ZWriteEnable=false;ZFunc=LESS;
        VertexShader=compile vs_3_0 VS(0.6);
        PixelShader=compile ps_3_0 green();
    }
    pass Copy <string Script="RenderColorTarget=;RenderDepthStencilTarget=;Draw=Buffer;";>{
        ZEnable=false;
        VertexShader=compile vs_3_0 VS(0);
        PixelShader=compile ps_3_0 show();
    }
}
