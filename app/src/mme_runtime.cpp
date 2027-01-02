// Windows-only, explicitly enabled offline FX host. Only trusted inputs should
// be used. The shader compiler and the graphics driver are not a sandbox.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <d3d9.h>
#include <d3dx9.h>
#include <wrl/client.h>
#include <algorithm>
#include <array>
#include <cmath>
#include <climits>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <map>
#include <memory>
#include <stdexcept>
#include <string>
#include <vector>

namespace {
using Microsoft::WRL::ComPtr;
using Texture = ComPtr<IDirect3DTexture9>;
using Surface = ComPtr<IDirect3DSurface9>;
using Handle = D3DXHANDLE;
using V = D3DXVECTOR4;
using M = D3DXMATRIX;
using Error = std::runtime_error;
using std::string;
namespace fs = std::filesystem;

struct Options {
    const wchar_t *root, *effect, *material;
    const char* overrides;
    UINT w,h,accessory;
    float scale, opacity;
    const void* stop;
    int (*stopped)(const void*);
};
struct Part {
    float diffuse[4],ambient[4],specular[4],toon[4],edge[4],tint[6][4];
    UINT count,texture,sphere,ramp,flags;
};
struct Control {
    const wchar_t* name;
    float matrix[16], value;
    UINT morph;
};
struct Mesh {
    float world[16];
    const wchar_t* name;
    const float* vertices;
    const UINT* indices;
    const Part* parts;
    UINT nv,ni,nm;
    const Control* controls;
    UINT controlCount;
    float opacity;
};
struct Bitmap { const BYTE* pixels; UINT width,height; };
struct Frame {
    float view[16],projection[16],shadowMatrix[16],eye[4],light[4],color[4];
    const Mesh* meshes;
    const Bitmap* maps;
    UINT count,images,number,shadow,shadowSize,screenOwner;
    Bitmap monitor;
};
static_assert(sizeof(Frame)==296 && sizeof(Part)==196 && sizeof(Control)==80 && sizeof(Mesh)==128 && sizeof(Options)==72);

void check(HRESULT hr,const char* what){
    if(FAILED(hr)){
        char msg[384];
        std::snprintf(msg,sizeof(msg),"%s (0x%08lX)",what,static_cast<unsigned long>(hr));
        throw Error(msg);
    }
}
#define DX(call) check((call),#call)
bool eq(const char* a,const char* b){return a && b && !_stricmp(a,b);}
string trim(const string& s){
    auto i=s.find_first_not_of(" \t\r\n");
    return i==string::npos ? "" : s.substr(i,s.find_last_not_of(" \t\r\n")-i+1);
}
string upper(string s){
    for(char& c:s) if(c>='a'&&c<='z') c-=32;
    return s;
}
using Commands=std::vector<std::pair<string,string>>;
Commands parse(const string& text){
    Commands result;
    for(size_t i=0,j;i<text.size();i=j+1){
        j=text.find(';',i);
        if(j==string::npos)j=text.size();
        auto item=trim(text.substr(i,j-i));
        if(item.empty()) continue;
        auto k=item.find('=');
        result.emplace_back(trim(item.substr(0,k)),k==string::npos?"":trim(item.substr(k+1)));
    }
    return result;
}
fs::path decoded(const string& s){
    if(s.empty()||s.size()>INT_MAX)throw Error("Invalid FX path");
    for(UINT page: {UINT(CP_UTF8),932u}){
        std::wstring buf(s.size(),0);
        int n=MultiByteToWideChar(page,MB_ERR_INVALID_CHARS,s.data(),int(s.size()),buf.data(),int(buf.size()));
        if(n>0){buf.resize(n);return fs::path(buf);}
    }
    throw Error("Invalid filename encoding");
}
struct Library {
    fs::path root;
    fs::path resolve(const fs::path& from,const string& name) const {
        auto rel=decoded(name);
        if(rel.has_root_path()||name.find(':')!=string::npos)throw Error("Absolute FX reference: "+name);
        auto p=(from.parent_path()/rel).lexically_normal();
        auto path=p.lexically_relative(root);
        if(path.empty()||*path.begin()==L"..")throw Error("Reference outside FX root: "+name);
        fs::path cursor=root;
        for(auto& item:path){
            cursor/=item;
            DWORD attr=GetFileAttributesW(cursor.c_str());
            if(attr==INVALID_FILE_ATTRIBUTES)throw Error("Missing FX resource: "+name);
            if(attr&FILE_ATTRIBUTE_REPARSE_POINT)throw Error("Redirected file in FX root");
        }
        return p;
    }
    std::vector<char> read(const fs::path& file,bool source=true){
        if(!fs::is_regular_file(file))throw Error("Missing FX resource: "+file.filename().u8string());
        auto size=fs::file_size(file);
        // All D3DX *FromFileInMemory calls and ID3DXInclude::Open take UINT.
        if(!size||size>UINT_MAX)throw Error("Invalid D3DX input length: "+file.filename().u8string());
        std::vector<char> data(size);
        std::ifstream in(file,std::ios::binary);
        if(!in.read(data.data(),size))throw Error("Could not read "+file.filename().u8string());
        if(source){
            if(std::memchr(data.data(),0,data.size()))throw Error("Expected text FX source");
            if(size>=3&&!std::memcmp(data.data(),"\xef\xbb\xbf",3))data.erase(data.begin(),data.begin()+3);
        }
        return data;
    }
};
struct Includes final:ID3DXInclude {
    Library& lib;
    fs::path main;
    struct Source {fs::path path;std::vector<char> bytes;};
    std::map<const void*,Source> live;
    string error;
    Includes(Library& lib,const fs::path& main):lib(lib),main(main){}
    HRESULT STDMETHODCALLTYPE Open(D3DXINCLUDE_TYPE,LPCSTR name,LPCVOID parent,LPCVOID* ptr,UINT* len) override {
        try{
            if(!name)throw Error("Missing include name");
            auto it=live.find(parent);
            auto p=lib.resolve(it==live.end()?main:it->second.path,name);
            // Close removes a completed include. Reuse in sibling branches is legal.
            if(fs::equivalent(main,p))throw Error("Cyclic include: "+p.filename().u8string());
            for(auto& entry:live)if(fs::equivalent(entry.second.path,p))
                throw Error("Cyclic include: "+p.filename().u8string());
            auto data=lib.read(p);
            *ptr=data.data(); *len=UINT(data.size());
            live.emplace(*ptr,Source{p,std::move(data)});
            return S_OK;
        }catch(const std::exception& ex){error=ex.what();return E_FAIL;}
    }
    HRESULT STDMETHODCALLTYPE Close(LPCVOID p) override {live.erase(p);return S_OK;}
};
struct Window {
    HWND hwnd=CreateWindowExW(0,L"STATIC",L"M3WE FX",WS_POPUP,0,0,1,1,nullptr,nullptr,GetModuleHandleW(nullptr),nullptr);
    ~Window(){if(hwnd) DestroyWindow(hwnd);}
};
const char* annotation(ID3DXEffect* e,Handle p,const char* name){
    const char* value=nullptr;
    if(auto a=e->GetAnnotationByName(p,name))DX(e->GetString(a,&value));
    return value?value:"";
}
bool flag(ID3DXEffect* e,Handle p,const char* name,bool want){
    BOOL value=FALSE;
    if(auto a=e->GetAnnotationByName(p,name)){DX(e->GetBool(a,&value));return bool(value)==want;}
    return true;
}
bool matches(const std::wstring& pat,const wchar_t* text){
    size_t k=0,i=0,star=string::npos,prev=0;
    while(text[i]){
        if(k<pat.size()&&pat[k]==L'*'){star=k++;prev=i;}
        else if(k<pat.size()&&(pat[k]==L'?'||towlower(pat[k])==towlower(text[i]))){++k;++i;}
        else if(star!=string::npos){k=star+1;i=++prev;}
        else return false;
    }
    while(k<pat.size()&&pat[k]==L'*')++k;
    return k==pat.size();
}
bool subset(const char* rule,UINT index,UINT total){
    if(!*rule)return true;
    const string s(rule);
    for(size_t i=0,j;i<s.size();i=j+1){
        j=s.find(',',i);if(j==string::npos)j=s.size();
        auto part=trim(s.substr(i,j-i));
        auto dash=part.find('-');
        UINT a=dash==0?0:UINT(std::stoul(part)),b=a;
        if(dash!=string::npos)b=dash+1==part.size()?total-1:UINT(std::stoul(part.substr(dash+1)));
        if(a<=index&&index<=b)return true;
    }
    return false;
}
D3DFORMAT format_of(string name){
    name=upper(name);
    if(name.compare(0,7,"D3DFMT_")==0)name.erase(0,7);
    else if(name.compare(0,4,"FMT_")==0)name.erase(0,4);
    if(name.empty())return D3DFMT_A8R8G8B8;
    #define FORMAT(x) if(name==#x)return D3DFMT_##x
    FORMAT(A8R8G8B8);FORMAT(X8R8G8B8);FORMAT(A8B8G8R8);FORMAT(A8);
    FORMAT(R16F);FORMAT(G16R16F);FORMAT(A16B16G16R16F);
    FORMAT(R32F);FORMAT(G32R32F);FORMAT(A32B32G32R32F);
    FORMAT(A16B16G16R16);FORMAT(A2R10G10B10);FORMAT(G16R16);
    FORMAT(R8G8B8);FORMAT(X8B8G8R8);FORMAT(A2B10G10R10);FORMAT(L8);FORMAT(L16);
    FORMAT(A4L4);FORMAT(A8L8);FORMAT(R5G6B5);FORMAT(A1R5G5B5);FORMAT(X1R5G5B5);
    FORMAT(R3G3B2);FORMAT(A8R3G3B2);FORMAT(A4R4G4B4);FORMAT(X4R4G4B4);
    FORMAT(V8U8);FORMAT(V16U16);FORMAT(Q8W8V8U8);FORMAT(Q16W16V16U16);
    FORMAT(A2W10V10U10);FORMAT(L6V5U5);FORMAT(X8L8V8U8);
    if(name=="CXV8U8")return D3DFMT_CxV8U8;
    FORMAT(D16);FORMAT(D24S8);FORMAT(D24X8);FORMAT(D32);FORMAT(D15S1);FORMAT(D24X4S4);
    FORMAT(D16_LOCKABLE);FORMAT(D32F_LOCKABLE);FORMAT(D24FS8);
    #ifndef D3D_DISABLE_9EX
    FORMAT(D32_LOCKABLE);FORMAT(S8_LOCKABLE);
    #endif
    #undef FORMAT
    throw Error("Unsupported render target format: "+name);
}
struct Target {
    Surface surface, depth;
    Texture texture;
    D3DCOLOR color=0;
    float z=1.f;
    UINT w=0,h=0;
    Commands rules;
};
struct Parameter {
    Handle handle;
    D3DXPARAMETER_DESC desc;
    string sem;
};
// Small numeric targets used by TEXTUREVALUE are sampled once per
// completed frame, never between the materials of the same object.
struct Feedback {
    Handle handle;
    Target* source;
    Surface staging;
    std::vector<V> values;
};
struct Program {
    fs::path file;
    ComPtr<ID3DXEffect> code;
    D3DXEFFECT_DESC info{};
    std::vector<Parameter> args;
    std::vector<Feedback> feedback;
    std::map<string,Target*> targets;
    std::vector<Target*> offscreen;
    bool screen=false;
    Handle tech=nullptr;
    Commands script;
};
struct WindowQuad { float xyz[3],uv[2]; };
const WindowQuad quad[]={
    {{-1,1,0},{0,0}},{{1,1,0},{1,0}},{{-1,-1,0},{0,1}},{{1,-1,0},{1,1}}
};

class Host {
    Window window;
    ComPtr<IDirect3D9> api;
    ComPtr<IDirect3DDevice9> device;
    ComPtr<IDirect3DVertexDeclaration9> layout;
    ComPtr<ID3DXEffectPool> pool;
    Surface readback;
    Library lib;
    UINT width,height;
    float scale,opacity;
    std::map<fs::path,Program> programs;
    std::map<string,Target> targets;
    std::vector<std::pair<string,string>> descriptions;
    std::vector<Texture> maps;
    Texture monitor;
    std::map<string,float> overrides;
    D3DCAPS9 caps{};
    Texture source;
    Target output, shadowMap;
    ComPtr<ID3DXEffect> defaultZ;
    Program *main=nullptr,*material=nullptr;
    bool accessory=false;
    bool translucent=false;
    bool hasFeedback=false, historyReady=false;
    UINT previousFrame=0;
    const Frame* frame=nullptr;
    size_t draws=0, instructions=0, effectDraws=0;
    const void* stop;
    int (*stopped)(const void*);
    void checkStop() const {
        if(stop && stopped(stop))throw Error("Stopped");
    }
    string gpu;
    void validateExtent(UINT w,UINT h)const{
        if(!w||!h||w>caps.MaxTextureWidth||h>caps.MaxTextureHeight)
            throw Error("D3D9 texture "+std::to_string(w)+"x"+std::to_string(h)+
                " exceeds device dimensions "+std::to_string(caps.MaxTextureWidth)+"x"+std::to_string(caps.MaxTextureHeight));
    }
    void init(){
        if(!window.hwnd)throw Error("No device window");
        api.Attach(Direct3DCreate9(D3D_SDK_VERSION));
        if(!api)throw Error("Direct3D 9 unavailable");
        D3DADAPTER_IDENTIFIER9 adapter{};
        DX(api->GetAdapterIdentifier(0,0,&adapter));gpu=adapter.Description;
        D3DPRESENT_PARAMETERS desc{};
        desc.BackBufferWidth=desc.BackBufferHeight=1;
        desc.Windowed=TRUE;desc.SwapEffect=D3DSWAPEFFECT_DISCARD;desc.hDeviceWindow=window.hwnd;
        DX(api->CreateDevice(0,D3DDEVTYPE_HAL,window.hwnd,D3DCREATE_HARDWARE_VERTEXPROCESSING|D3DCREATE_FPU_PRESERVE,&desc,&device));
        DX(device->GetDeviceCaps(&caps));
        validateExtent(width,height);
        DX(D3DXCreateEffectPool(&pool));
        output.w=width;output.h=height;
        DX(device->CreateRenderTarget(width,height,D3DFMT_A8R8G8B8,D3DMULTISAMPLE_NONE,0,FALSE,&output.surface,nullptr));
        DX(device->CreateDepthStencilSurface(width,height,D3DFMT_D24S8,D3DMULTISAMPLE_NONE,0,TRUE,&output.depth,nullptr));
        DX(device->CreateOffscreenPlainSurface(width,height,D3DFMT_A8R8G8B8,D3DPOOL_SYSTEMMEM,&readback,nullptr));
        DX(device->CreateTexture(width,height,1,0,D3DFMT_A8R8G8B8,D3DPOOL_MANAGED,&source,nullptr));
        const D3DVERTEXELEMENT9 decl[]={
            {0,0,D3DDECLTYPE_FLOAT3,0,D3DDECLUSAGE_POSITION,0},
            {0,12,D3DDECLTYPE_FLOAT3,0,D3DDECLUSAGE_NORMAL,0},
            {0,24,D3DDECLTYPE_FLOAT2,0,D3DDECLUSAGE_TEXCOORD,0},
            {0,32,D3DDECLTYPE_FLOAT1,0,D3DDECLUSAGE_TEXCOORD,9},
            {0,36,D3DDECLTYPE_FLOAT4,0,D3DDECLUSAGE_TEXCOORD,1},
            {0,52,D3DDECLTYPE_FLOAT4,0,D3DDECLUSAGE_TEXCOORD,2},
            {0,68,D3DDECLTYPE_FLOAT4,0,D3DDECLUSAGE_TEXCOORD,3},
            {0,84,D3DDECLTYPE_FLOAT4,0,D3DDECLUSAGE_TEXCOORD,4},D3DDECL_END()
        };
        DX(device->CreateVertexDeclaration(decl,&layout));
    }
    static V vector(ID3DXEffect* e,Handle a,V initial){
        if(a){
            D3DXPARAMETER_DESC d{};DX(e->GetParameterDesc(a,&d));
            DX(e->GetFloatArray(a,&initial.x,std::min(4u,d.Columns)));
        }
        return initial;
    }
    void target(Program& p,const Parameter& arg){
        auto e=p.code.Get();auto h=arg.handle;
        string name=arg.desc.Name;
        const bool shared=(arg.desc.Flags&D3DX_PARAMETER_SHARED)!=0;
        string key=shared?name:p.file.u8string()+"|"+name;
        bool depth=arg.sem=="RENDERDEPTHSTENCILTARGET";
        bool off=arg.sem=="OFFSCREENRENDERTARGET";
        auto [it,added]=targets.try_emplace(key);
        auto& rt=it->second;
        if(added){
            auto ann=[&](const char* a){return e->GetAnnotationByName(h,a);};
            V ratio=vector(e,ann("ViewPortRatio"),V(1,1,0,0));
            V dim=vector(e,ann("Dimensions"),V(width*ratio.x,height*ratio.y,0,0));
            if(auto a=ann("Width"))DX(e->GetFloat(a,&dim.x));
            if(auto a=ann("Height"))DX(e->GetFloat(a,&dim.y));
            if(!(dim.x>0&&dim.y>0&&double(dim.x)<=UINT_MAX&&double(dim.y)<=UINT_MAX))throw Error("Invalid target dimensions: "+name);
            rt.w=std::max(1u,UINT(dim.x));rt.h=std::max(1u,UINT(dim.y));
            string fmt=annotation(e,h,"Format");
            auto format=depth&&fmt.empty()?D3DFMT_D24S8:format_of(fmt);
            validateExtent(rt.w,rt.h);
            if(!depth){
                int levels=1;
                if(auto a=ann("MipLevels"))DX(e->GetInt(a,&levels));
                else if(auto a=ann("Levels"))DX(e->GetInt(a,&levels));
                if(levels<0)throw Error("Invalid target mip levels: "+name);
                DWORD usage=D3DUSAGE_RENDERTARGET;
                if(levels!=1){
                    D3DDISPLAYMODE mode{};
                    DX(device->GetDisplayMode(0,&mode));
                    if(api->CheckDeviceFormat(0,D3DDEVTYPE_HAL,mode.Format,usage|D3DUSAGE_AUTOGENMIPMAP,D3DRTYPE_TEXTURE,format)!=D3D_OK)
                        throw Error("Automatic mipmaps unavailable for "+name);
                    usage|=D3DUSAGE_AUTOGENMIPMAP;
                }
                DX(device->CreateTexture(rt.w,rt.h,levels==1?1:0,usage,format,D3DPOOL_DEFAULT,&rt.texture,nullptr));
                DX(rt.texture->GetSurfaceLevel(0,&rt.surface));
                DX(device->ColorFill(rt.surface.Get(),nullptr,0));
            }
            if(depth||off){
                // A script may bind this surface again. Discard is also
                // invalid for lockable formats, even if no lock is requested.
                DX(device->CreateDepthStencilSurface(rt.w,rt.h,depth?format:D3DFMT_D24S8,D3DMULTISAMPLE_NONE,0,FALSE,&rt.depth,nullptr));
            }
            if(off){
                V v=vector(e,ann("ClearColor"),V(0,0,0,0));
                rt.color=D3DCOLOR_COLORVALUE(v.x,v.y,v.z,v.w);
                if(auto a=ann("ClearDepth"))DX(e->GetFloat(a,&rt.z));
                rt.rules=parse(annotation(e,h,"DefaultEffect"));
                if(const char* note=annotation(e,h,"Description"); *note)
                    descriptions.emplace_back(name,note);
                p.offscreen.push_back(&rt);
            }
        }
        p.targets[name]=&rt;
        if(!depth)DX(e->SetTexture(h,rt.texture.Get()));
    }
    void resource(Program& p,const Parameter& arg,const char* name){
        auto data=lib.read(lib.resolve(p.file,name),false);
        D3DXIMAGE_INFO info{};
        DX(D3DXGetImageInfoFromFileInMemory(data.data(),UINT(data.size()),&info));
        validateExtent(info.Width,info.Height);
        auto e=p.code.Get();int levels=0;
        auto a=e->GetAnnotationByName(arg.handle,"MipLevels");
        if(!a)a=e->GetAnnotationByName(arg.handle,"Levels");
        if(a)DX(e->GetInt(a,&levels));
        if(levels<0)throw Error("Invalid mip levels");
        if(info.ResourceType==D3DRTYPE_CUBETEXTURE){
            ComPtr<IDirect3DCubeTexture9> cube;
            DX(D3DXCreateCubeTextureFromFileInMemoryEx(device.Get(),data.data(),UINT(data.size()),D3DX_DEFAULT_NONPOW2,
                levels,0,D3DFMT_UNKNOWN,D3DPOOL_MANAGED,D3DX_DEFAULT,D3DX_FILTER_BOX,0,nullptr,nullptr,&cube));
            DX(e->SetTexture(arg.handle,cube.Get()));
        }else{
            Texture t;
            DX(D3DXCreateTextureFromFileInMemoryEx(device.Get(),data.data(),UINT(data.size()),
                D3DX_DEFAULT_NONPOW2,D3DX_DEFAULT_NONPOW2,levels,0,D3DFMT_UNKNOWN,D3DPOOL_MANAGED,
                D3DX_DEFAULT,D3DX_FILTER_BOX,0,nullptr,nullptr,&t));
            DX(e->SetTexture(arg.handle,t.Get()));
        }
    }
    Program& compile(const fs::path& file){
        auto [it,inserted]=programs.try_emplace(file);
        auto& p=it->second;
        if(!inserted)return p;
        p.file=file;
        Includes includes(lib,file);
        auto data=lib.read(file);
        const D3DXMACRO defines[]={{"_INDEX","TEXCOORD9"},{"MME_MIPMAP","1"},{nullptr,nullptr}};
        ComPtr<ID3DXBuffer> errors;
        HRESULT hr=D3DXCreateEffect(device.Get(),data.data(),UINT(data.size()),defines,&includes,
            D3DXSHADER_OPTIMIZATION_LEVEL3|D3DXSHADER_ENABLE_BACKWARDS_COMPATIBILITY,pool.Get(),&p.code,&errors);
        if(FAILED(hr)){
            string reason=includes.error;
            if(errors)reason+=string(" ")+static_cast<const char*>(errors->GetBufferPointer());
            throw Error("FX compile "+file.filename().u8string()+": "+reason);
        }
        auto e=p.code.Get();
        DX(e->GetDesc(&p.info));
        for(UINT i=0;i<p.info.Parameters;++i){
            Parameter arg{};
            arg.handle=e->GetParameter(nullptr,i);
            DX(e->GetParameterDesc(arg.handle,&arg.desc));
            arg.sem=upper(arg.desc.Semantic?arg.desc.Semantic:"");
            const auto& sem=arg.sem;
            if(sem=="STANDARDSGLOBAL"){
                p.screen=eq(annotation(e,arg.handle,"ScriptClass"),"scene")
                      ||eq(annotation(e,arg.handle,"ScriptOrder"),"postprocess");
                string script=annotation(e,arg.handle,"Script");
                for(auto& [key,value]:parse(script))if(eq(key.c_str(),"Technique")){
                    p.tech=e->GetTechniqueByName(value.c_str());
                    if(!p.tech)throw Error("Unknown technique "+value);
                }
            }else if(sem=="OFFSCREENRENDERTARGET"||sem=="RENDERCOLORTARGET"||sem=="RENDERDEPTHSTENCILTARGET"){
                target(p,arg);
            }else if(arg.desc.Type>=D3DXPT_TEXTURE&&arg.desc.Type<=D3DXPT_TEXTURECUBE){
                auto filename=annotation(e,arg.handle,"ResourceName");
                if(*filename)resource(p,arg,filename);
            }else p.args.push_back(arg);
        }
        for(auto& arg:p.args)if(arg.sem=="TEXTUREVALUE"){
            string name=annotation(e,arg.handle,"TextureName");
            auto found=p.targets.find(name);
            if(found==p.targets.end()||!found->second->surface)
                throw Error("Unknown TEXTUREVALUE target: "+name);
            Target& rt=*found->second;
            D3DSURFACE_DESC format{};
            DX(rt.surface->GetDesc(&format));
            UINT count=std::max(1u,arg.desc.Elements);
            if(arg.desc.Class!=D3DXPC_VECTOR||arg.desc.Type!=D3DXPT_FLOAT||arg.desc.Columns!=4
                ||count>size_t(rt.w)*rt.h
                ||(format.Format!=D3DFMT_A32B32G32R32F&&format.Format!=D3DFMT_A16B16G16R16F))
                throw Error("Expected floating-point TEXTUREVALUE target and float4 array: "+name);
            Feedback item{arg.handle,&rt,{},std::vector<V>(count)};
            DX(device->CreateOffscreenPlainSurface(rt.w,rt.h,format.Format,D3DPOOL_SYSTEMMEM,&item.staging,nullptr));
            p.feedback.push_back(std::move(item));
            hasFeedback=true;
        }
        if(!p.tech)DX(e->FindNextValidTechnique(nullptr,&p.tech));
        if(!p.tech)throw Error("No valid technique in "+file.filename().u8string());
        p.script=parse(annotation(e,p.tech,"Script"));
        for(auto& cmd:p.script)if(eq(cmd.first.c_str(),"ScriptExternal"))p.screen=true;
        return p;
    }
    void finishFeedback(){
        for(auto& entry:programs)for(auto& item:entry.second.feedback){
            DX(device->GetRenderTargetData(item.source->surface.Get(),item.staging.Get()));
            D3DSURFACE_DESC desc{};
            DX(item.staging->GetDesc(&desc));
            D3DLOCKED_RECT lock{};
            DX(item.staging->LockRect(&lock,nullptr,D3DLOCK_READONLY));
            for(size_t i=0;i<item.values.size();++i){
                auto row=static_cast<const BYTE*>(lock.pBits)+(i/desc.Width)*lock.Pitch;
                const size_t x=i%desc.Width;
                if(desc.Format==D3DFMT_A32B32G32R32F)
                    std::memcpy(&item.values[i].x,row+16*x,16);
                else D3DXFloat16To32Array(&item.values[i].x,reinterpret_cast<const D3DXFLOAT16*>(row+8*x),4);
            }
            DX(item.staging->UnlockRect());
            DX(entry.second.code->SetVectorArray(item.handle,item.values.data(),UINT(item.values.size())));
        }
    }
    // Assign per-frame semantics after M3WE has evaluated skinning, morphs
    // and the camera. D3DX matrices use the transposed row-vector convention.
    void bind(Program& p,const Mesh* mesh=nullptr,const Part* part=nullptr,UINT index=0){
        auto& f=*frame;
        auto e=p.code.Get();
        // A screen pass inherits its accessory's evaluated world transform.
        // Without a scene accessory it has a virtual owner at MMD's default Si.
        const Mesh* owner=!mesh && p.screen && f.screenOwner<objects() ? &f.meshes[f.screenOwner] : nullptr;
        M self;
        if(owner)self=M(owner->world);
        else D3DXMatrixScaling(&self,10*scale,10*scale,10*scale);
        M world=mesh?M(mesh->world):self,view(f.view),proj(f.projection);
        if(mesh && accessory && mesh==f.meshes+f.count-1)self=world;
        V direction(f.light);
        for(auto& arg:p.args){
            auto a=arg.handle;auto& d=arg.desc;
            const string& sem=arg.sem;
            const bool light=eq(annotation(e,a,"Object"),"Light");
            auto vec=[&](const V& c){DX(e->SetFloatArray(a,&c.x,std::min(4u,d.Columns)));};
            auto scalar=[&](float value){
                if(d.Type==D3DXPT_BOOL)DX(e->SetBool(a,value!=0));
                else if(d.Type==D3DXPT_INT)DX(e->SetInt(a,int(std::clamp(double(value),-2147483648.,2147483647.))));
                else DX(e->SetFloat(a,value));
            };
            if(auto value=overrides.find(d.Name);&p==main&&value!=overrides.end()&&d.Class==D3DXPC_SCALAR){
                scalar(value->second);continue;
            }
            if(sem=="CONTROLOBJECT"){
                const char* obj=annotation(e,a,"name");
                if(!*obj)obj=annotation(e,a,"Name");
                const Mesh* actor=nullptr;
                if(!*obj||eq(obj,"(self)")) actor=mesh?mesh:owner;
                else if(!eq(obj,"(OffscreenOwner)")){
                    auto filename=decoded(obj).filename();
                    if(_wcsicmp(filename.c_str(),main->file.stem().concat(L".x").c_str())==0)actor=owner;
                    else{
                        for(UINT i=0;i<objects();++i){
                            if(!_wcsicmp(filename.c_str(),f.meshes[i].name)){actor=&f.meshes[i];break;}
                        }
                        if(!actor)continue;
                    }
                }
                const char* itemName=annotation(e,a,"item");
                if(!*itemName)itemName=annotation(e,a,"Item");
                const bool matrix=d.Class==D3DXPC_MATRIX_COLUMNS||d.Class==D3DXPC_MATRIX_ROWS;
                M transform=actor?M(actor->world):self;
                const bool scalarControl=!matrix&&d.Columns==1;
                const Control* binding=nullptr;
                if(actor&&*itemName&&actor->controlCount){
                    const auto label=decoded(itemName).wstring();
                    for(UINT i=0;i<actor->controlCount;++i){
                        auto& control=actor->controls[i];
                        if(label!=control.name)continue;
                        if(bool(control.morph)!=scalarControl)continue;
                        binding=&control;
                        break;
                    }
                    if(binding&&binding->morph){scalar(binding->value);continue;}
                    if(binding)transform=M(binding->matrix);
                }
                string item=upper(itemName);
                float size=std::hypot(transform._11,transform._12,transform._13);
                V xyz(transform._41,transform._42,transform._43,1);
                if(matrix)DX(e->SetMatrix(a,&transform));
                else if(d.Type==D3DXPT_BOOL)scalar(1);
                else if(!binding&&(item=="RXYZ"||item=="RX"||item=="RY"||item=="RZ")){
                    float divisor=size>0?size:1.f;
                    V rot(std::asin(std::clamp(-transform._32/divisor,-1.f,1.f)),
                          std::atan2(transform._31,transform._33),std::atan2(transform._12,transform._22),0);
                    if(d.Columns>1)vec(rot);
                    else scalar(item=="RX"?rot.x:item=="RY"?rot.y:rot.z);
                }else if(d.Columns>1)vec(xyz);
                else if(item=="TR")scalar(actor?actor->opacity:opacity);
                else if(item=="SI")scalar(D3DXMatrixDeterminant(&transform)<0 ? -size : size);
                else if(item.empty())scalar(size);
                else if(item=="X")scalar(xyz.x);
                else if(item=="Y")scalar(xyz.y);
                else if(item=="Z")scalar(xyz.z);
                else scalar(0);
            }else if(d.Class==D3DXPC_MATRIX_COLUMNS||d.Class==D3DXPC_MATRIX_ROWS){
                string base=sem;
                bool transpose=false,inverse=false;
                auto remove=[&](const string& suffix){
                    if(base.size()<suffix.size()||base.compare(base.size()-suffix.size(),suffix.size(),suffix))return false;
                    base.resize(base.size()-suffix.size());return true;
                };
                transpose=remove("TRANSPOSE");
                inverse=remove("INVERSE");
                if(!transpose)transpose=remove("TRANSPOSE");
                M m;
                if(base=="WORLD")m=world;
                else if(base=="WORLDVIEWPROJECTION"||base=="VIEWPROJECTION"||base=="VIEW"||base=="PROJECTION"||base=="WORLDVIEW"){
                    if(light){
                        D3DXVECTOR3 pos(-direction.x*64,-direction.y*64,-direction.z*64),center(0,0,0);
                        D3DXVECTOR3 up=std::abs(direction.y)>.99f?D3DXVECTOR3(0,0,1):D3DXVECTOR3(0,1,0);
                        M v,pr;D3DXMatrixLookAtLH(&v,&pos,&center,&up);
                        M lightVP(f.shadowMatrix),inv;
                        if(!D3DXMatrixInverse(&inv,nullptr,&v))throw Error("Degenerate light view");
                        pr=inv*lightVP;
                        m=base=="WORLDVIEWPROJECTION"?world*lightVP:base=="VIEWPROJECTION"?lightVP:base=="PROJECTION"?pr:base=="VIEW"?v:world*v;
                    }else m=base=="WORLDVIEWPROJECTION"?world*view*proj:base=="VIEWPROJECTION"?view*proj:base=="PROJECTION"?proj:base=="VIEW"?view:world*view;
                }else continue;
                if(inverse&&!D3DXMatrixInverse(&m,nullptr,&m))throw Error("Singular world matrix");
                if(transpose)D3DXMatrixTranspose(&m,&m);
                DX(e->SetMatrix(a,&m));
            }else if(sem=="TIME")scalar(f.number/30.f);
            else if(sem=="ELAPSEDTIME")scalar(1.f/30.f);
            else if(sem=="VIEWPORTPIXELSIZE")vec(V(float(width),float(height),0,0));
            else if(sem=="DIRECTION"&&light)vec(direction);
            else if(sem=="POSITION"&&!light)vec(V(f.eye));
            else if(sem=="DIRECTION"&&!light)vec(V(view._13,view._23,view._33,0));
            else if(eq(d.Name,"transp")&&sem.empty())scalar(translucent);
            else if(sem=="GROUNDSHADOWCOLOR")vec(V(0,0,0,0.5f));
            else if(light&&(sem=="DIFFUSE"||sem=="AMBIENT"||sem=="SPECULAR"))vec(V(f.color));
            else if(part&&mesh){
                auto& m=*part;
                // MME also publishes the combined colors by name. Older FX
                // take material opacity and the specular exponent from .w.
                if(sem.empty()&&eq(d.Name,"EgColor")){
                    V color(m.diffuse);
                    for(int k=0;k<3;++k)color[k]=std::clamp(m.ambient[k]+m.diffuse[k]*f.color[k],0.f,1.f);
                    vec(color);
                }else if(sem.empty()&&eq(d.Name,"SpcColor")){
                    V color(m.specular);
                    for(int k=0;k<3;++k)color[k]*=f.color[k];
                    vec(color);
                }else if(sem=="DIFFUSE"||sem=="AMBIENT")vec(V(m.diffuse));
                else if(sem=="EMISSIVE")vec(V(m.ambient));
                else if(sem=="SPECULAR"){V spec(m.specular); spec.w=1;vec(spec);}
                else if(sem=="SPECULARPOWER")scalar(m.specular[3]);
                else if(sem=="EDGECOLOR")vec(V(m.edge));
                else if(sem=="TOONCOLOR")vec(V(m.toon));
                else if(sem=="MULTIPLYINGTEXTURE")vec(V(m.tint[0]));
                else if(sem=="MULTIPLYINGSPHERETEXTURE")vec(V(m.tint[1]));
                else if(sem=="MULTIPLYINGTOONTEXTURE")vec(V(m.tint[2]));
                else if(sem=="ADDINGTEXTURE")vec(V(m.tint[3]));
                else if(sem=="ADDINGSPHERETEXTURE")vec(V(m.tint[4]));
                else if(sem=="ADDINGTOONTEXTURE")vec(V(m.tint[5]));
                else if(eq(d.Name,"use_texture"))scalar(m.texture!=0);
                else if(eq(d.Name,"use_spheremap"))scalar(m.sphere!=0);
                else if(eq(d.Name,"use_toon"))scalar((m.flags&4)!=0);
                else if(eq(d.Name,"spadd"))scalar((m.flags&2)!=0);
                else if(eq(d.Name,"use_subtexture"))scalar((m.flags&32)!=0);
                else if(eq(d.Name,"opadd"))scalar((m.flags&64)!=0);
                else if(eq(d.Name,"parthf"))scalar(f.shadow==2);
                else if(eq(d.Name,"VertexCount"))scalar(float(mesh->nv));
                else if(eq(d.Name,"SubsetCount"))scalar(float(mesh->nm));
                else if(eq(d.Name,"SubsetIndex"))scalar(float(index));
            }
        }
        if(part){
            for(UINT i=0;i<p.info.Parameters;++i){
                Handle h=e->GetParameter(nullptr,i);D3DXPARAMETER_DESC d{};DX(e->GetParameterDesc(h,&d));
                UINT id;
                if(eq(d.Semantic,"MATERIALTEXTURE"))id=part->texture;
                else if(eq(d.Semantic,"MATERIALSPHEREMAP"))id=part->sphere;
                else if(eq(d.Semantic,"MATERIALTOONTEXTURE"))id=part->ramp;
                else continue;
                DX(e->SetTexture(h,image(id)));
            }
        }
    }
    IDirect3DTexture9* image(UINT id) const {
        if(id==UINT_MAX)return frame->monitor.pixels?monitor.Get():maps.at(0).Get();
        return maps.at(id).Get();
    }
    void uploadMonitor(){
        const auto& b=frame->monitor;
        if(!b.pixels)return;
        if(!monitor){
            validateExtent(b.width,b.height);
            DX(device->CreateTexture(b.width,b.height,0,0,D3DFMT_A8R8G8B8,D3DPOOL_MANAGED,&monitor,nullptr));
        }
        D3DSURFACE_DESC desc{};
        DX(monitor->GetLevelDesc(0,&desc));
        if(desc.Width!=b.width||desc.Height!=b.height)throw Error("Invalid monitor dimensions");
        D3DLOCKED_RECT lock{};
        DX(monitor->LockRect(0,&lock,nullptr,0));
        for(UINT y=0;y<b.height;++y)std::memcpy(static_cast<BYTE*>(lock.pBits)+size_t(y)*lock.Pitch,
            b.pixels+size_t(y)*b.width*4,b.width*4);
        DX(monitor->UnlockRect(0));
        if(monitor->GetLevelCount()>1)DX(D3DXFilterTexture(monitor.Get(),nullptr,0,D3DX_FILTER_BOX));
    }
    void upload(const BYTE* pixels){
        D3DLOCKED_RECT lock{};
        DX(source->LockRect(0,&lock,nullptr,0));
        for(UINT y=0;y<height;y++)std::memcpy(static_cast<BYTE*>(lock.pBits)+size_t(y)*lock.Pitch,pixels+size_t(y)*width*4,width*4);
        DX(source->UnlockRect(0));
        uploadMonitor();
        while(maps.size()<=frame->images){
            UINT w=1,h=1;
            const BYTE white[]={255,255,255,255};
            const BYTE* rgba=white;
            if(!maps.empty()){
                auto& b=frame->maps[maps.size()-1];
                rgba=b.pixels;w=b.width;h=b.height;
            }
            validateExtent(w,h);
            Texture t;
            DX(device->CreateTexture(w,h,0,0,D3DFMT_A8R8G8B8,D3DPOOL_MANAGED,&t,nullptr));
            DX(t->LockRect(0,&lock,nullptr,0));
            for(UINT y=0;y<h;++y){
                BYTE* dst=static_cast<BYTE*>(lock.pBits)+size_t(y)*lock.Pitch;
                auto src=rgba+size_t(y)*w*4;
                for(UINT k=0;k<w*4;k+=4){
                    dst[k]=src[k+2];dst[k+1]=src[k+1];dst[k+2]=src[k];dst[k+3]=src[k+3];
                }
            }
            DX(t->UnlockRect(0));
            if(t->GetLevelCount()>1)DX(D3DXFilterTexture(t.Get(),nullptr,0,D3DX_FILTER_BOX));
            maps.push_back(t);
        }
    }
    void targetsFor(Target& color,Target* depth,Target* extra=nullptr){
        if(!color.surface)throw Error("Expected color target");
        for(UINT i=0;i<16;++i)DX(device->SetTexture(i,nullptr));
        DX(device->SetDepthStencilSurface(nullptr));
        DX(device->SetRenderTarget(1,nullptr));
        DX(device->SetRenderTarget(0,color.surface.Get()));
        if(extra)DX(device->SetRenderTarget(1,extra->surface.Get()));
        if(depth&&depth->w>=color.w&&depth->h>=color.h)DX(device->SetDepthStencilSurface(depth->depth.Get()));
        D3DVIEWPORT9 viewport{0,0,color.w,color.h,0,1};
        DX(device->SetViewport(&viewport));
    }
    void state(D3DRENDERSTATETYPE key,DWORD value){DX(device->SetRenderState(key,value));}
    void setup(bool geometry,bool doubleSided=false){
        state(D3DRS_ZENABLE,geometry);state(D3DRS_ZWRITEENABLE,geometry);
        state(D3DRS_ZFUNC,D3DCMP_LESSEQUAL);
        state(D3DRS_CULLMODE,geometry&&!doubleSided?D3DCULL_CCW:D3DCULL_NONE);
        state(D3DRS_ALPHATESTENABLE,geometry);state(D3DRS_ALPHAFUNC,D3DCMP_GREATER);state(D3DRS_ALPHAREF,0);
        // Screen passes inherit the host's straight-alpha blend unless
        // the pass explicitly disables it for a copy or an intermediate map.
        state(D3DRS_ALPHABLENDENABLE,TRUE);state(D3DRS_SRCBLEND,D3DBLEND_SRCALPHA);
        state(D3DRS_DESTBLEND,D3DBLEND_INVSRCALPHA);
        state(D3DRS_COLORWRITEENABLE,15);
        state(D3DRS_LIGHTING,FALSE);
    }
    void sceneColor(Target& target){
        // Compose M3WE's straight-alpha result over the script's clear color.
        setup(false);
        DX(device->SetVertexShader(nullptr));DX(device->SetPixelShader(nullptr));
        DX(device->SetFVF(D3DFVF_XYZRHW|D3DFVF_TEX1));
        DX(device->SetTexture(0,source.Get()));
        DX(device->SetTextureStageState(0,D3DTSS_COLOROP,D3DTOP_SELECTARG1));
        DX(device->SetTextureStageState(0,D3DTSS_COLORARG1,D3DTA_TEXTURE));
        DX(device->SetTextureStageState(0,D3DTSS_ALPHAOP,D3DTOP_SELECTARG1));
        DX(device->SetTextureStageState(0,D3DTSS_ALPHAARG1,D3DTA_TEXTURE));
        float r=target.w-.5f,b=target.h-.5f;
        float screen[][6]={{-.5f,-.5f,0,1,0,0},{r,-.5f,0,1,1,0},{-.5f,b,0,1,0,1},{r,b,0,1,1,1}};
        DX(device->DrawPrimitiveUP(D3DPT_TRIANGLESTRIP,2,screen,sizeof(screen[0])));
        DX(device->SetTexture(0,nullptr));
    }
    Handle technique(Program& p,const Part& m,UINT index,UINT total,bool plot){
        auto e=p.code.Get();
        for(int mode=plot?2:frame->shadow&&(m.flags&16)?1:0;mode>=(plot?2:0);--mode){
            for(UINT i=0;i<p.info.Techniques;++i){
                auto t=e->GetTechnique(i);
                auto name=annotation(e,t,"MMDPass");
                if(plot?!eq(name,"zplot"):(*name&&!eq(name,mode?"object_ss":"object")))continue;
                if(!subset(annotation(e,t,"Subset"),index,total))continue;
                if(!plot&&(!flag(e,t,"UseTexture",m.texture!=0)||!flag(e,t,"UseSphereMap",m.sphere!=0)||
                   !flag(e,t,"UseToon",(m.flags&4)!=0)))continue;
                if(SUCCEEDED(e->ValidateTechnique(t)))return t;
            }
        }
        if(plot)return nullptr;
        throw Error("No matching object technique: "+p.file.filename().u8string());
    }
    // s0 in an object_ss pass is the host's light-space depth sampler.
    // Explicit pass bindings take precedence over this default.
    void shadowSampler(Handle tech,ID3DXEffect* e){
        if(!frame->shadow||!eq(annotation(e,tech,"MMDPass"),"object_ss"))return;
        ComPtr<IDirect3DBaseTexture9> tex;
        DX(device->GetTexture(0,&tex));
        if(tex)return;
        DX(device->SetTexture(0,shadowMap.texture.Get()));
        DX(device->SetSamplerState(0,D3DSAMP_ADDRESSU,D3DTADDRESS_CLAMP));
        DX(device->SetSamplerState(0,D3DSAMP_ADDRESSV,D3DTADDRESS_CLAMP));
        DX(device->SetSamplerState(0,D3DSAMP_MINFILTER,D3DTEXF_LINEAR));
        DX(device->SetSamplerState(0,D3DSAMP_MAGFILTER,D3DTEXF_LINEAR));
    }
    ID3DXEffect* defaultPlot(const Mesh& mesh,const Part& part){
        // Used only for materials without their own zplot technique.
        if(!defaultZ){
            static const char src[]=R"(
                float4x4 lightVP;
                float alpha;
                texture albedo;
                sampler tex=sampler_state {Texture=<albedo>; MinFilter=Linear; MagFilter=Linear;};
                struct Vertex {float4 pos:POSITION;float2 zw:TEXCOORD0;float2 uv:TEXCOORD1;};
                Vertex vs(float4 p:POSITION,float2 uv:TEXCOORD0){
                    Vertex v;v.pos=mul(p,lightVP);v.zw=v.pos.zw;v.uv=uv;return v;
                }
                float4 ps(Vertex v):COLOR0{
                    clip(tex2D(tex,v.uv).a*alpha-0.01);
                    return float4(v.zw.x/v.zw.y,0,0,1);
                }
                technique Depth { pass Z {
                    VertexShader=compile vs_3_0 vs();
                    PixelShader=compile ps_3_0 ps();
                }}
            )";
            ComPtr<ID3DXBuffer> errors;
            HRESULT hr=D3DXCreateEffect(device.Get(),src,sizeof(src)-1,nullptr,nullptr,0,nullptr,&defaultZ,&errors);
            if(FAILED(hr)&&errors)throw Error(static_cast<const char*>(errors->GetBufferPointer()));
            DX(hr);
        }
        auto e=defaultZ.Get();
        M vp=M(mesh.world)*M(frame->shadowMatrix);
        DX(e->SetMatrix("lightVP",&vp));
        DX(e->SetTexture("albedo",image(part.texture)));
        DX(e->SetFloat("alpha",part.diffuse[3]));
        DX(e->SetTechnique(e->GetTechnique(0)));
        return e;
    }
    void geometry(const Mesh& mesh,Program* p,Target& dest,Target* depth,bool plot=false){
        if(!mesh.ni||mesh.opacity<=0)return;
        UINT offset=0;
        for(UINT i=0;i<mesh.nm;++i){
            auto& m=mesh.parts[i];
            if(m.count>mesh.ni-offset||m.count%3)throw Error("Invalid mesh");
            const UINT* start=mesh.indices+offset;
            offset+=m.count;
            if(!m.count||(!p&&m.diffuse[3]<=0))continue;
            if(plot&&(!(m.flags&8)||m.diffuse[3]<=0))continue;
            auto draw=[&]{
                DX(device->DrawIndexedPrimitiveUP(D3DPT_TRIANGLELIST,0,mesh.nv,m.count/3,start,D3DFMT_INDEX32,
                    mesh.vertices,25*sizeof(float)));
                ++draws;
                if(p&&!plot)++effectDraws;
            };
            setup(true,(m.flags&1)!=0);
            DX(device->SetVertexDeclaration(layout.Get()));
            if(!p&&!plot){
                // A post-rendered accessory still needs occlusion by the model.
                DX(device->SetVertexShader(nullptr));DX(device->SetPixelShader(nullptr));
                M world(mesh.world),view(frame->view),projection(frame->projection);
                DX(device->SetTransform(D3DTS_WORLD,&world));DX(device->SetTransform(D3DTS_VIEW,&view));
                DX(device->SetTransform(D3DTS_PROJECTION,&projection));
                state(D3DRS_COLORWRITEENABLE,0);state(D3DRS_ALPHATESTENABLE,FALSE);
                draw();state(D3DRS_COLORWRITEENABLE,15);
                continue;
            }
            Handle t=p?technique(*p,m,i,mesh.nm,plot):nullptr;
            ID3DXEffect* e;
            if(t){
                e=p->code.Get();
                DX(e->SetTechnique(t));
                bind(*p,&mesh,&m,i);
            }else{
                e=defaultPlot(mesh,m);
                t=e->GetCurrentTechnique();
            }
            auto script=parse(annotation(e,t,"Script"));
            if(!script.empty()){
                execute(*p,t,script,dest,depth,&mesh,&m,start);
            }else{
                UINT passes=0;
                DX(e->Begin(&passes,0));
                for(UINT j=0;j<passes;++j){
                    auto commands=parse(annotation(e,e->GetPass(t,j),"Script"));
                    for(auto& [op,v]:commands)
                        if(upper(op)!="DRAW"||upper(v)!="GEOMETRY")throw Error("Unsupported object pass: "+op+"="+v);
                    DX(e->BeginPass(j));shadowSampler(t,e);draw();DX(e->EndPass());
                }
                DX(e->End());
            }
        }
        if(offset!=mesh.ni)throw Error("Material index count mismatch");
    }
    UINT objects() const{return frame->count-(accessory?1:0);}
    void plotShadows(){
        if(!frame->shadow)return;
        if(!shadowMap.texture){
            auto side=frame->shadowSize;
            validateExtent(side,side);
            shadowMap.w=shadowMap.h=side;
            DX(device->CreateTexture(side,side,1,D3DUSAGE_RENDERTARGET,D3DFMT_R32F,D3DPOOL_DEFAULT,&shadowMap.texture,nullptr));
            DX(shadowMap.texture->GetSurfaceLevel(0,&shadowMap.surface));
            DX(device->CreateDepthStencilSurface(side,side,D3DFMT_D24S8,D3DMULTISAMPLE_NONE,0,TRUE,&shadowMap.depth,nullptr));
        }
        targetsFor(shadowMap,&shadowMap);
        DX(device->Clear(0,nullptr,D3DCLEAR_TARGET|D3DCLEAR_ZBUFFER,0xffffffff,1,0));
        for(UINT i=0;i<objects();++i)geometry(frame->meshes[i],material,shadowMap,&shadowMap,true);
    }
    void scenePass(Target& color,Target* depth){
        if(material){
            if(!depth||!depth->depth)throw Error("Material pass requires a depth target");
            for(UINT i=0;i<objects();++i)geometry(frame->meshes[i],material,color,depth);
        }else sceneColor(color);
    }
    void offscreen(Program& p){
        // Later declarations often produce maps read by earlier ones.
        for(auto it=p.offscreen.rbegin();it!=p.offscreen.rend();++it){
            auto& rt=**it;
            targetsFor(rt,&rt);
            DX(device->Clear(0,nullptr,D3DCLEAR_TARGET|D3DCLEAR_ZBUFFER,rt.color,rt.z,0));
            for(UINT i=0;i<objects();++i){
                auto& mesh=frame->meshes[i];
                for(auto& [mask,fx]:rt.rules){
                    if(mask.empty()||eq(mask.c_str(),"self")||!matches(decoded(mask).wstring(),mesh.name))continue;
                    if(!fx.empty()&&!eq(fx.c_str(),"hide")){
                        auto& child=compile(lib.resolve(p.file,fx));
                        if(child.screen||!child.offscreen.empty())throw Error("Nested offscreen script unsupported: "+fx);
                        geometry(mesh,&child,rt,&rt);
                    }
                    break;
                }
            }
        }
    }
    static UINT passIndex(ID3DXEffect* e,Handle t,const string& name){
        auto a=e->GetPassByName(t,name.c_str());
        D3DXTECHNIQUE_DESC info{};DX(e->GetTechniqueDesc(t,&info));
        for(UINT i=0;i<info.Passes;++i)if(a&&a==e->GetPass(t,i))return i;
        throw Error("Unknown pass: "+name);
    }
    void execute(Program& p,Handle tech,const Commands& script,Target& base,Target* baseDepth,
                 const Mesh* mesh=nullptr,const Part* part=nullptr,const UINT* indices=nullptr){
        auto e=p.code.Get();
        Target *color=&base,*depth=baseDepth,*extra=nullptr;
        auto targetOf=[&](const string& name,Target* fallback)->Target*{
            if(name.empty())return fallback;
            auto it=p.targets.find(name);
            if(it==p.targets.end())throw Error("Unknown target: "+name);
            return it->second;
        };
        auto param=[&](const string& name){
            Handle h=e->GetParameterByName(nullptr,name.c_str());
            if(!h)throw Error("Unknown parameter: "+name);
            return h;
        };
        float z=1;
        DWORD clear=0;
        struct Loop {size_t pos,count,index;};
        std::vector<Loop> loops;
        bool written=false;
        for(size_t ip=0;ip<script.size();++ip){
            checkStop();
            ++instructions;
            auto& [key,value]=script[ip];
            string op=upper(key),v=upper(value);
            if(op=="RENDERCOLORTARGET0"||op=="RENDERCOLORTARGET")color=targetOf(value,&base);
            else if(op=="RENDERCOLORTARGET1")extra=targetOf(value,nullptr);
            else if(op=="RENDERDEPTHSTENCILTARGET")depth=targetOf(value,baseDepth);
            else if(op=="CLEARSETCOLOR"){
                V c=vector(e,param(value),V(0,0,0,0));
                clear=D3DCOLOR_COLORVALUE(c.x,c.y,c.z,c.w);
            }else if(op=="CLEARSETDEPTH")DX(e->GetFloat(param(value),&z));
            else if(op=="LOOPBYCOUNT"){
                double count;
                if(auto a=e->GetParameterByName(nullptr,value.c_str())){
                    D3DXPARAMETER_DESC d{}; DX(e->GetParameterDesc(a,&d));
                    if(d.Type==D3DXPT_INT){
                        int n=0;DX(e->GetInt(a,&n));count=n;
                    }else{
                        float n=0;DX(e->GetFloat(a,&n));count=n;
                    }
                }else count=std::stod(value);
                if(!std::isfinite(count)||count>=double(SIZE_MAX))throw Error("Invalid LoopByCount value");
                if(count<1){
                    size_t skip=1;
                    while(++ip<script.size()){
                        auto keyword=upper(script[ip].first);
                        if(keyword=="LOOPBYCOUNT")++skip;
                        if(keyword=="LOOPEND"&&!--skip)break;
                    }
                    if(skip)throw Error("Missing LoopEnd");
                }else loops.push_back({ip,size_t(count),0});
            }else if(op=="LOOPGETINDEX"){
                if(loops.empty())throw Error("LoopGetIndex outside loop");
                const auto index=loops.back().index;
                auto target=param(value);
                D3DXPARAMETER_DESC d{}; DX(e->GetParameterDesc(target,&d));
                if(d.Type==D3DXPT_FLOAT)DX(e->SetFloat(target,float(index)));
                else{
                    if(index>INT_MAX)throw Error("LoopGetIndex does not fit a D3DX int");
                    DX(e->SetInt(target,int(index)));
                }
            }else if(op=="LOOPEND"){
                if(loops.empty())throw Error("Unexpected LoopEnd");
                if(++loops.back().index<loops.back().count)ip=loops.back().pos;
                else loops.pop_back();
            }else{
                targetsFor(*color,depth,extra);
                if(op=="CLEAR"&&(v=="COLOR"||v=="DEPTH")){
                    DX(device->Clear(0,nullptr,v=="COLOR"?D3DCLEAR_TARGET:D3DCLEAR_ZBUFFER,clear,z,0));
                }else if(op=="SCRIPTEXTERNAL"&&v=="COLOR"&&!mesh){
                    scenePass(*color,depth);
                    if(color==&base)written=true;
                }else if(op=="PASS"){
                    auto j=passIndex(e,tech,value);
                    auto commands=parse(annotation(e,e->GetPass(tech,j),"Script"));
                    bool object=mesh!=nullptr;
                    for(auto& [cmd,arg]:commands){
                        string mode=upper(arg);
                        if(upper(cmd)!="DRAW"||(mode!="BUFFER"&&mode!="GEOMETRY"))
                            throw Error("Unsupported pass command: "+cmd+"="+arg);
                        object=mode=="GEOMETRY";
                    }
                    if(object&&!mesh)throw Error("Geometry pass without a mesh");
                    setup(object,part&&(part->flags&1));
                    if(object)DX(device->SetVertexDeclaration(layout.Get()));
                    else DX(device->SetFVF(D3DFVF_XYZ|D3DFVF_TEX1));
                    UINT count=0;
                    DX(e->Begin(&count,0));DX(e->BeginPass(j));
                    if(object){
                        shadowSampler(tech,e);
                        DX(device->DrawIndexedPrimitiveUP(D3DPT_TRIANGLELIST,0,mesh->nv,part->count/3,indices,
                            D3DFMT_INDEX32,mesh->vertices,25*sizeof(float)));
                    }else DX(device->DrawPrimitiveUP(D3DPT_TRIANGLESTRIP,2,quad,sizeof(WindowQuad)));
                    ++draws;
                    if(&base!=&shadowMap)++effectDraws;
                    DX(e->EndPass());DX(e->End());
                    if(color==&base)written=true;
                }else throw Error("Unsupported scene script: "+key+"="+value);
            }
        }
        if(mesh)targetsFor(base,baseDepth);
        if(!loops.empty()||(!written&&!mesh))throw Error("Missing LoopEnd or no pass to final output");
    }
public:
    UINT textureSide()const noexcept{return std::max(caps.MaxTextureWidth,caps.MaxTextureHeight);}
    Host(const Options& options,UINT& flags):lib{options.root},width(options.w),height(options.h),
        scale(options.scale),opacity(options.opacity),stop(options.stop),stopped(options.stopped){
        checkStop();
        init();
        for(auto& [key,val]:parse(options.overrides)){
            auto number=std::stof(val);
            if(eq(key.c_str(),"transp")){
                if(number!=0 && number!=1)throw Error("transp expects 0 or 1");
                translucent=number!=0;
            }else overrides[key]=number;
        }
        main=&compile(options.effect);
        accessory=options.accessory&&!main->screen;
        if(*options.material){
            if(!main->screen&&!accessory)throw Error("--material needs a scene FX or an X accessory");
            material=&compile(options.material);
            if(material->screen)throw Error("--material must be an object effect");
        }else if(!main->screen&&!accessory)material=main;
        for(auto& [key,val]:overrides){
            auto h=main->code->GetParameterByName(nullptr,key.c_str());
            D3DXPARAMETER_DESC d{};
            if(!h||FAILED(main->code->GetParameterDesc(h,&d))||d.Class!=D3DXPC_SCALAR)
                throw Error("Unknown scalar: "+key);
        }
        flags=(!material?1:0)|(accessory?2:0);
    }
    int description(size_t i,const char** name,const char** text) const noexcept{
        if(i>=descriptions.size())return 0;
        *name=descriptions[i].first.c_str();
        *text=descriptions[i].second.c_str();
        return 1;
    }
    string describe() const{
        return gpu+" / Direct3D 9 / "+(main->screen?"scene":accessory?"accessory":"material");
    }
private:
    void renderScene(const Frame& f){
        checkStop();
        draws=instructions=effectDraws=0;
        DX(device->BeginScene());
        plotShadows();
        offscreen(*main);
        if(material&&material!=main)offscreen(*material);
        targetsFor(output,&output);
        DX(device->Clear(0,nullptr,D3DCLEAR_TARGET|D3DCLEAR_ZBUFFER,0xffffffff,1.f,0));
        if(main->screen){
            DX(main->code->SetTechnique(main->tech));bind(*main);
            execute(*main,main->tech,main->script,output,&output);
        }
        else{
            scenePass(output,&output);
            if(accessory){
                if(!material)for(UINT i=0;i<objects();++i)geometry(f.meshes[i],nullptr,output,&output);
                geometry(f.meshes[objects()],main,output,&output);
            }
        }
        if(!effectDraws)throw Error("No FX draws for the supplied scene");
        DX(device->EndScene());
        if(hasFeedback)finishFeedback();
    }
public:
    string render(const Frame& f,BYTE* pixels){
        if(accessory&&f.count==0)throw Error("No X mesh");
        frame=&f;
        upload(pixels);
        // Seed the first frame and discontinuous seeks with the current
        // transform. A zero previous projection invalidates motion vectors.
        if(hasFeedback&&(!historyReady||previousFrame+1!=f.number))renderScene(f);
        renderScene(f);
        previousFrame=f.number;
        historyReady=true;
        DX(device->GetRenderTargetData(output.surface.Get(),readback.Get()));
        D3DLOCKED_RECT lock{};
        DX(readback->LockRect(&lock,nullptr,D3DLOCK_READONLY));
        for(UINT y=0;y<height;++y){
            auto dst=pixels+size_t(y)*width*4;
            std::memcpy(dst,static_cast<BYTE*>(lock.pBits)+size_t(y)*lock.Pitch,width*4);
            // MMD's display target is opaque. Intermediate alpha is preserved.
            for(UINT x=3;x<width*4;x+=4)dst[x]=255;
        }
        DX(readback->UnlockRect());
        frame=nullptr;
        return std::to_string(programs.size())+" FX, "+std::to_string(targets.size())+" targets, "+
            std::to_string(instructions)+" commands, "+std::to_string(draws)+" draws";
    }
};
}
extern "C" Host* fx_open(const Options* o,UINT* flags,char* msg,size_t cap) noexcept {
    try{
        // Only the optional Direct3D 9 renderer needs the legacy redistributable.
        // Keep a system-directory reference alive before the first delayed import.
        static const HMODULE d3dx=LoadLibraryExW(L"d3dx9_43.dll",nullptr,LOAD_LIBRARY_SEARCH_SYSTEM32);
        if(!d3dx)throw Error(u8"Direct3D 9 に必要な D3DX9_43.dll が見つかりません。Slang を選択してください。 / D3DX9_43.dll is unavailable. Select Slang.");
        auto engine=std::make_unique<Host>(*o,*flags);
        std::snprintf(msg,cap,"%s",engine->describe().c_str());
        return engine.release();
    }catch(const std::exception& ex){std::snprintf(msg,cap,"%s",ex.what());}
    catch(...){std::snprintf(msg,cap,"Failed to initialize Direct3D 9");}
    return nullptr;
}
extern "C" int fx_render(Host* engine,const Frame* frame,BYTE* bgra,char* msg,size_t cap) noexcept {
    try{
        auto result=engine->render(*frame,bgra);
        std::snprintf(msg,cap,"%s",result.c_str());return 0;
    }catch(const std::exception& ex){std::snprintf(msg,cap,"%s",ex.what());}
    catch(...){std::snprintf(msg,cap,"Direct3D 9 render failed");}
    return 1;
}
extern "C" int fx_description(const Host* host,size_t index,const char** name,const char** text) noexcept {
    return host->description(index,name,text);
}
extern "C" UINT fx_texture_side(const Host* host) noexcept {
    return host->textureSide();
}
extern "C" void fx_close(Host* host) noexcept {delete host;}
