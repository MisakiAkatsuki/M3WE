// Tiny inherits the dimensions and floating point format across layers.
// Accumulate twice by calling the same pass from the technique.
float Standard:STANDARDSGLOBAL<string ScriptClass="scene"; string ScriptOrder="postprocess";> = 0.8;
texture screen:RENDERCOLORTARGET;
shared texture2D Tiny:RENDERCOLORTARGET;
sampler source=sampler_state{Texture=<Tiny>;MinFilter=POINT;MagFilter=POINT;};
float4 ClearColor={0,0,0,1};
int i=0;
float4 FullVS(float4 p:POSITION):POSITION{return p;}
float4 ShowPS():COLOR0{float4 v=tex2D(source,float2(0.5,0.5));return i==0?float4(v.r,0,0,0):float4(0,v.r,0,0);}
technique T<string Script="RenderColorTarget0=screen;ScriptExternal=Color;RenderColorTarget0=;ClearSetColor=ClearColor;Clear=Color;LoopByCount=2;LoopGetIndex=i;Pass=Show;LoopEnd=;";>{
 // Accumulate RGB with zero alpha. The default MMD alpha test discards it.
 pass Show<string Script="Draw=Buffer;";>{AlphaTestEnable=false;AlphaBlendEnable=true;SrcBlend=ONE;DestBlend=ONE;ZEnable=false;VertexShader=compile vs_3_0 FullVS();PixelShader=compile ps_3_0 ShowPS();}
}
