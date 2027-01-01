// Four texels are written before the second pass. TEXTUREVALUE reads the
// image at the last frame boundary, while an ordinary sampler reads it now.
float Standard:STANDARDSGLOBAL<string ScriptClass="scene"; string ScriptOrder="postprocess";> = 0.8;
float t:TIME<bool SyncInEditMode=true;>;
texture screen:RENDERCOLORTARGET;
shared texture2D Tiny:RENDERCOLORTARGET<int Width=2;int Height=2;string Format="A16B16G16R16F";>;
float4 State[2][2]:TEXTUREVALUE<string TextureName="Tiny";>;
sampler source=sampler_state{Texture=<Tiny>;MinFilter=POINT;MagFilter=POINT;};
float4 FullVS(float4 p:POSITION):POSITION{return p;}
float4 UpdatePS():COLOR0{return float4(1,t,0,1);}
float4 ShowPS():COLOR0{return float4(State[0][1].r,tex2D(source,float2(0.75,0.75)).r,State[1][1].g,1);}
technique T<string Script="RenderColorTarget0=screen;ScriptExternal=Color;RenderColorTarget0=Tiny;Pass=Update;RenderColorTarget0=;Pass=Show;";>{
 pass Update<string Script="Draw=Buffer;";>{AlphaBlendEnable=false;ZEnable=false;VertexShader=compile vs_3_0 FullVS();PixelShader=compile ps_3_0 UpdatePS();}
 pass Show<string Script="Draw=Buffer;";>{AlphaBlendEnable=false;ZEnable=false;VertexShader=compile vs_3_0 FullVS();PixelShader=compile ps_3_0 ShowPS();}
}
