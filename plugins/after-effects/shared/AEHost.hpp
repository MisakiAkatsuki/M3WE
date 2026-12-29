#pragma once
#include "Link.hpp"
#ifndef __APPLE__
#include "LinkColor.hpp"
#endif
#include "AEConfig.h"
#include "entry.h"
#include "AE_IO.h"
#include "AE_Macros.h"
#include "AE_EffectCBSuites.h"
#include "AEGP_SuiteHandler.h"

namespace link3 {
inline void host(A_Err err) {
    if(err) throw std::runtime_error("After Effects の処理でエラーが発生しました ("+number(err)+")");
}
template<class Ch> std::basic_string<Ch> take(AEGP_SuiteHandler& suites, AEGP_MemHandle m) {
    if(!m) return {};
    auto *mem=suites.MemorySuite1();
    void *ptr=nullptr;
    auto err=mem->AEGP_LockMemHandle(m,&ptr);
    std::basic_string<Ch> str;
    if(!err) {
        if(ptr) str.assign(static_cast<Ch*>(ptr));
        mem->AEGP_UnlockMemHandle(m);
    }
    mem->AEGP_FreeMemHandle(m);
    host(err);
    return str;
}
inline wstring takeText(AEGP_SuiteHandler& suites, AEGP_MemHandle m) {
#ifdef __APPLE__
    auto text=take<A_UTF16Char>(suites,m);
    if(text.empty())return {};
    return wide([[NSString alloc] initWithCharacters:reinterpret_cast<const unichar*>(text.data())
                                             length:text.size()]);
#else
    return take<wchar_t>(suites,m);
#endif
}
// AE may provide only a tile of the target. Always keep the worker's full
// frame projection, including at half/quarter resolution and for ROI renders.
inline void pixels(const Reply &reply,PF_EffectWorld *world,int depth=0,A_long left=0,A_long top=0) {
    reply.image(reply.head.w,reply.head.h);
    check(world && world->data && left>=0 && top>=0 &&
          int64_t(left)+world->width<=reply.head.w && int64_t(top)+world->height<=reply.head.h,
          "描画先が画像の範囲外です");
    if(!depth)depth=PF_WORLD_IS_DEEP(world)?16:8;
    // Adjustment layers return AE's own samples, not a new linked image.
    auto channel=[&](const unsigned char* p,int i) {
#ifndef __APPLE__
        if(reply.head.kind==1)return straightChannel(p[i],p[3]);
#endif
        return p[i];
    };
    for(A_long y=0;y<world->height;y++) {
        auto source=reply.data.data()+(size_t(y+top)*reply.head.w+left)*4;
        auto row=reinterpret_cast<BYTE*>(world->data)+intptr_t(world->rowbytes)*y;
        if(depth==32) {
            auto out=reinterpret_cast<PF_PixelFloat*>(row);
            constexpr float f=1.f/255.f;
            for(A_long x=0;x<world->width;x++,source+=4)
                out[x]={source[3]*f,channel(source,2)*f,channel(source,1)*f,channel(source,0)*f};
        }else if(depth==16) {
            auto out=reinterpret_cast<PF_Pixel16*>(row);
            auto deep=[](BYTE v){return static_cast<A_u_short>((uint32_t(v)*32768+127)/255);};
            for(A_long x=0;x<world->width;x++,source+=4)
                out[x]={deep(source[3]),deep(channel(source,2)),deep(channel(source,1)),deep(channel(source,0))};
        }else{
            auto out=reinterpret_cast<PF_Pixel8*>(row);
            for(A_long x=0;x<world->width;x++,source+=4)
                out[x]={source[3],channel(source,2),channel(source,1),channel(source,0)};
        }
    }
}
inline double seconds(const A_Time& t){return t.scale?double(t.value)/t.scale:0;}
struct Asset {
    wstring path;
    string fields;
    std::vector<wstring> motions;
    Asset()=default;
    Asset(wstring p):path(std::move(p)){}
};
inline Asset asset(AEGP_SuiteHandler& s,AEGP_ItemH item) {
    AEGP_FootageH media=nullptr;
    AEGP_ItemType type=AEGP_ItemType_NONE;
    host(s.ItemSuite9()->AEGP_GetItemType(item,&type));
    if(type!=AEGP_ItemType_FOOTAGE)return {};
    host(s.FootageSuite5()->AEGP_GetMainFootageFromItem(item,&media));
    AEGP_MemHandle h=nullptr;
    AEGP_FootageSignature kind{};
    if(!media || s.FootageSuite5()->AEGP_GetFootageSignature(media,&kind)) return {};
    if(kind!=AEGP_FootageSignature_SOLID) {
        A_long files=0;
        if(!s.FootageSuite5()->AEGP_GetFootageNumFiles(media,&files,nullptr) && files>0 &&
           !s.FootageSuite5()->AEGP_GetFootagePath(media,0,AEGP_FOOTAGE_MAIN_FILE_INDEX,&h) && h)
            return takeText(s,h);
        return {};
    }
    // Generated solids carry their link in the source item, so every duplicate
    // has the same durable reference even after reopening an AEP.
    h=nullptr;
    if(!s.ItemSuite9()->AEGP_GetItemComment(item,&h) && h) {
        wstring t=takeText(s,h);
        if(!t.starts_with(prefix))return {};
        auto end=t.find_first_of(L"\r\n");
        auto path=t.substr(0,end).substr(prefix.size());
        if(!extension(path) || !absolutePath(path))return {};
        Asset a(path);
        // The item comment is plain data from an AEP. Re-encode each field
        // rather than splicing user-controlled JSON or JS into a command.
        if(isMmd)while(end!=wstring::npos){
            auto begin=t.find_first_not_of(L"\r\n",end);
            if(begin==wstring::npos)break;
            end=t.find_first_of(L"\r\n",begin);
            auto row=t.substr(begin,end-begin);
            if(!row.starts_with(L"VMD "))continue;
            auto p=row.find(L' ',4),q=p==wstring::npos?p:row.find(L' ',p+1);
            check(q!=wstring::npos,"PMM のモーション情報が不正です");
            auto file=row.substr(q+1);
            auto actor=std::stoul(row.substr(4,p-4)),start=std::stoul(row.substr(p+1,q-p-1));
            check(absolutePath(file)&&suffix(file,L".vmd")&&actor>0&&actor<=1000000&&start<=1000000&&a.motions.size()<128,
                  "PMM のモーション情報が不正です");
            a.fields+=a.motions.empty()?",\"motions\":[":",";
            a.fields+="{\"actor\":"+number(actor)+",\"start\":"+number(start)+",\"path\":"+quote(encode(file))+"}";
            a.motions.push_back(file);
        }
        if(!a.motions.empty())a.fields+="]";
        return a;
    }
    return {};
}
inline wstring footage(AEGP_SuiteHandler& s,AEGP_ItemH item){return asset(s,item).path;}
inline string inputPixels(PF_EffectWorld *world,int depth=0,int width=0,int height=0) {
    check(world && world->data && world->width>0 && world->height>0 &&
        uint64_t(world->width)*world->height<=32u*1024*1024,"調整レイヤーのサイズが無効です");
    const auto left=width?world->origin_x:0,top=height?world->origin_y:0;
    if(!width)width=world->width;
    if(!height)height=world->height;
    check(left>=0 && top>=0 && int64_t(left)+world->width<=width && int64_t(top)+world->height<=height,
          "調整レイヤーの範囲が不正です");
    string data(size_t(width)*height*4,'\0');
    if(!depth)depth=PF_WORLD_IS_DEEP(world)?16:8;
    for(A_long y=0;y<world->height;y++) {
        auto dest=reinterpret_cast<unsigned char*>(data.data())+(size_t(top+y)*width+left)*4;
        const auto row=reinterpret_cast<const BYTE*>(world->data)+intptr_t(world->rowbytes)*y;
        for(A_long x=0;x<world->width;++x,dest+=4) {
            if(depth==32){
                auto p=reinterpret_cast<const PF_PixelFloat*>(row)[x];
                auto b=[](float v){return BYTE(v>0.f ? std::min(v,1.f)*255.f+0.5f : 0.f);};
                dest[0]=b(p.blue);dest[1]=b(p.green);dest[2]=b(p.red);dest[3]=b(p.alpha);
            }else if(depth==16){
                auto p=reinterpret_cast<const PF_Pixel16*>(row)[x];
                auto b=[](A_u_short v){return BYTE(std::min(255u,(uint32_t(v)*255+16384)/32768));};
                dest[0]=b(p.blue);dest[1]=b(p.green);dest[2]=b(p.red);dest[3]=b(p.alpha);
            }else{
                auto p=reinterpret_cast<const PF_Pixel8*>(row)[x];
                dest[0]=p.blue;dest[1]=p.green;dest[2]=p.red;dest[3]=p.alpha;
            }
        }
    }
    return data;
}
inline string jsData(string s) {
    for(const char *token:{"\xe2\x80\xa8","\xe2\x80\xa9"}) {
        for(size_t p=0;(p=s.find(token,p))!=string::npos;p+=6)
            s.replace(p,3,token[2]=='\xa8'?"\\u2028":"\\u2029");
    }
    return s;
}
inline string local(std::string_view s) {
#ifdef __APPLE__
    return string(s);
#else
    return encode(unicode(s),CP_ACP);
#endif
}
inline string jsx(AEGP_SuiteHandler& s,AEGP_PluginID id,const string& script) {
    AEGP_MemHandle result=nullptr,failure=nullptr;
    A_Err rc=s.UtilitySuite6()->AEGP_ExecuteScript(id,script.c_str(),FALSE,&result,&failure);
    auto response=take<char>(s,result);
    auto error=take<char>(s,failure);
    if(!error.empty()) throw std::runtime_error(error);
    host(rc); return response;
}
// Script results may use the platform code page. Keep file names ASCII on
// the script boundary and decode the original UTF-8 path exactly once.
inline wstring decodePath(std::string_view path) {
    string bytes;
    for(size_t i=0;i<path.size();++i) {
        if(path[i]!='%') {bytes.push_back(path[i]);continue;}
        check(i+2<path.size(),"パスが無効です");
        unsigned v=0;
        auto p=path.data()+i+1;
        auto r=std::from_chars(p,p+2,v,16);
        check(r.ec==std::errc() && r.ptr==p+2 && v>=32,"パスが無効です");
        bytes.push_back(char(v));i+=2;
    }
    return unicode(bytes);
}
// AE must own the native picker while other scripts have scheduled tasks.
// A raw Win32 modal loop can leave AE unable to start the next ScriptUI dialog.
inline wstring chooseFile(AEGP_SuiteHandler& s,AEGP_PluginID id,
                          const char* filter,bool save=false) {
    const string method=save?"saveDialog":"openDialog";
    const string prompt=save?"app.isoLanguage.indexOf('ja')===0?'名前を付けて保存':'Save As'":
                            "app.isoLanguage.indexOf('ja')===0?'開く':'Open'";
#ifdef __APPLE__
    // ExtendScript expects a filter callback on macOS and a mask on Windows.
    const auto ext=std::string_view(filter).substr(std::string_view(filter).rfind('.'));
    const string mask=save ? "" : ",function(f){return f instanceof Folder || "+
        string("f.name.toLowerCase().slice(-")+number(ext.size())+")==="+quote(ext)+";}";
#else
    const string mask=","+quote(filter);
#endif
    return decodePath(jsx(s,id,"(function(){var f=File."+method+"("+prompt+mask+
        ");return f?encodeURIComponent(f.fsName):'';})();"));
}
}
