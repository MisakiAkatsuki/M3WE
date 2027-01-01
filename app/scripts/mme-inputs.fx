// Expected at 30F in an unattended render: gray 188 / gray 128 /
// red 255 / green 255. A mouse click changes the last band in the editor.
float Script : STANDARDSGLOBAL < string ScriptClass="scene"; string ScriptOrder="postprocess"; > = 0.8;
texture inputColor : RENDERCOLORTARGET;
texture transfer : RENDERCOLORTARGET < int MipLevels=0; >;
sampler stored = sampler_state {
    Texture=<transfer>; MinFilter=Point; MagFilter=Point;
    MipFilter=Point; MaxMipLevel=1; AddressU=Clamp;
};
sampler decoded = sampler_state {
    Texture=<transfer>; MinFilter=Linear; MagFilter=Linear;
    MipFilter=Linear; MipMapLodBias=1.0; SRGBTexture=true;
};
float2 viewportSize : VIEWPORTPIXELSIZE;
float seconds : TIME;
float timeline : TIME <bool SyncInEditMode=true;>;
float delta : ELAPSEDTIME;
float2 cursor : MOUSEPOSITION;
float4 lmb : LEFTMOUSEDOWN;
float4 mmb : MIDDLEMOUSEDOWN;
float4 rmb : RIGHTMOUSEDOWN;
struct Varying {float4 clip : POSITION; float2 uv : TEXCOORD0;};
Varying VS(float4 p:POSITION,float2 uv:TEXCOORD0){
    Varying v; v.clip=p;v.uv=uv+0.5/viewportSize;return v;
}
float4 HalfTone(float2 uv:TEXCOORD0) : COLOR0 {
    return float4(0.5,0.5,0.5,1);
}
float4 ReadBack(float2 uv:TEXCOORD0) : COLOR0 {
    if(uv.x<0.25)return tex2Dlod(stored,float4(uv,0,0));
    if(uv.x<0.5)return tex2D(decoded,uv);
    if(uv.x<0.75)return float4(timeline,abs(timeline-seconds),0,1);
    if(lmb.z+mmb.z+rmb.z>0.0)return float4(cursor*0.5+0.5,1,1);
    return float4(abs(cursor.x),delta*30.0,abs(cursor.y),1);
}
technique Present <
    string Script="RenderColorTarget0=inputColor;ScriptExternal=Color;"
                  "RenderColorTarget0=transfer;Pass=Encode;"
                  "RenderColorTarget0=;Pass=View;";
> {
    pass Encode <string Script="Draw=Buffer;";> {
        SRGBWriteEnable=true; CullMode=None;
        VertexShader=compile vs_3_0 VS();
        PixelShader=compile ps_3_0 HalfTone();
    }
    pass View <string Script="Draw=Buffer;";> {
        FillMode=Solid; CullMode=None;
        VertexShader=compile vs_3_0 VS();
        PixelShader=compile ps_3_0 ReadBack();
    }
}
