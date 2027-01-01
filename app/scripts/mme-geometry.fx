// Scene geometry becomes a binary mask. The following full-screen pass
// colors the silhouettes cyan and the unoccupied space orange.
float Script : STANDARDSGLOBAL <
    string ScriptClass = "sceneorobject";
    string ScriptOrder = "postprocess";
> = 0.8;
texture source : RENDERCOLORTARGET;
texture mask : RENDERCOLORTARGET;
texture sceneZ : RENDERDEPTHSTENCILTARGET;
float4x4 wvp : WORLDVIEWPROJECTION;
float2 size : VIEWPORTPIXELSIZE;
float4 black = {0,0,0,1};
float farZ = 1;
sampler screenMask = sampler_state { Texture=<mask>; MinFilter=Point; MagFilter=Point; };
struct Vertex {float4 pos:POSITION; float2 uv:TEXCOORD0;};
Vertex ObjectVS(float4 p:POSITION, float2 u:TEXCOORD0){
    Vertex v;v.pos=mul(p,wvp);v.uv=u;return v;
}
float4 ObjectPS(float2 uv:TEXCOORD0):COLOR0{
    return float4(1,1,1,1);
}
Vertex ScreenVS(float4 p:POSITION,float2 u:TEXCOORD0){
    Vertex v;v.pos=p;v.uv=u+0.5/size;return v;
}
float4 ScreenPS(float2 uv:TEXCOORD0):COLOR0{
    // Use the exact 8-bit code for orange. 0.5 lies between codes 127 and 128.
    return tex2D(screenMask,uv).r>0.5 ? float4(0,1,1,1) : float4(1,128.0/255.0,0,1);
}
technique Show <
    string Script="RenderColorTarget=source;ScriptExternal=Color;"
        "RenderColorTarget=mask;RenderDepthStencilTarget=sceneZ;"
        "ClearSetColor=black;ClearSetDepth=farZ;Clear=Color;Clear=Depth;Pass=Build;"
        "RenderColorTarget=;RenderDepthStencilTarget=;Pass=Display;";
> {
    pass Build <string Script="Draw=Geometry;";>{
        VertexShader=compile vs_3_0 ObjectVS();
        PixelShader=compile ps_3_0 ObjectPS();
    }
    pass Display <string Script="Draw=Buffer;";>{
        VertexShader=compile vs_3_0 ScreenVS();
        PixelShader=compile ps_3_0 ScreenPS();
    }
}
