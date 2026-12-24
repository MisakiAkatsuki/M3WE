#pragma once
#include "AEHost.hpp"

namespace motion_io {
using namespace link3;
inline constexpr char motionFilter[]="MMD Motion:*.vmd";

// ExtendScript can use a legacy system code page for return strings. Delimit
// numeric options separately and percent-encode paths on the way back.
inline string token(std::string_view& line) {
    const auto n=line.find('|');
    check(n!=std::string_view::npos,"VMD の設定を取得できませんでした");
    string out(line.substr(0,n)); line.remove_prefix(n+1);return out;
}
inline int integer(std::string_view& line,int max=2147483647){
    auto field=token(line);
    int n=-1;
    auto end=field.data()+field.size();
    auto result=std::from_chars(field.data(),end,n);
    check(result.ec==std::errc() && result.ptr==end && n>=0 && n<=max,"VMD の設定が無効です");
    return n;
}
inline void load(AEGP_SuiteHandler& s,AEGP_PluginID id,const wstring& file){
    const auto info=ask(file,7);
    const string context=jsx(s,id,string(vmdScript)+"('context');");
    std::string_view target=context;
    int source=integer(target);
    auto project=decodePath(target);
    string models="[]";
    if(source)models="("+jsData(ask(project,5).text())+").models";
    const auto input=jsData(quote(encode(file)));
    const string result=jsx(s,id,string(vmdScript)+"('choose',{file:"+input+",models:"+models+"},"+jsData(info.text())+");");
    if(result=="cancel")return;
    std::string_view settings=result;
    int comp=integer(settings),w=integer(settings,30000),h=integer(settings,30000),
        actor=integer(settings,1000000),frames=integer(settings,1000001);
    check(w>0 && h>0 && frames>0,"VMD の読み込み設定が無効です");
    if(actor) {
        check(comp && source,"適用先の PMM を選択してください");
        // Fail before changing any AE items if the actor or motion is invalid.
        ask(project,0,",\"motions\":[{\"actor\":"+number(actor)+",\"start\":0,\"path\":"+input+"}]");
    }
    const auto keys=ask(file,8,",\"w\":"+number(w)+",\"h\":"+number(h),settings);
    const string opts="{file:"+input+",source:"+number(source)+",path:"+jsData(quote(encode(project)))+
        ",comp:"+number(comp)+",w:"+number(w)+",h:"+number(h)+",actor:"+number(actor)+",frames:"+number(frames)+"}";
    jsx(s,id,string(vmdScript)+"('apply',"+opts+","+jsData(keys.text())+","+rigScript+","+refreshScript+");");
}

// Bake the evaluated world transforms so a parent, expression, or a cut to
// another active camera is included. Native AE time is independent of VMD fps.
inline string sample(AEGP_SuiteHandler& s,int compId,bool camera,bool light,bool work){
    auto items=s.ItemSuite9();
    auto comps=s.CompSuite12();
    auto layers=s.LayerSuite9();
    AEGP_ItemH item=nullptr;AEGP_CompH comp=nullptr;
    host(items->AEGP_GetActiveItem(&item));
    check(item,"コンポジションを開いてください");
    A_long actual=0,w=0,h=0;
    host(items->AEGP_GetItemID(item,&actual));
    check(actual==compId,"書き出すコンポジションを選び直してください");
    host(comps->AEGP_GetCompFromItem(item,&comp));
    host(items->AEGP_GetItemDimensions(item,&w,&h));
    A_Time start{},duration{};
    if(work) {
        host(comps->AEGP_GetCompWorkAreaStart(comp,&start));
        host(comps->AEGP_GetCompWorkAreaDuration(comp,&duration));
    }else host(items->AEGP_GetItemDuration(item,&duration));
    const auto count=int(std::ceil(seconds(duration)*30.-1.e-6));
    check(count>=1 && count<=100000 && (camera||light),"カメラか平行ライトと、1～100,000 F の範囲を選んでください");
    A_long total=0;host(layers->AEGP_GetCompNumLayers(comp,&total));
    std::vector<AEGP_LayerH> cameras,lights;
    for(A_long i=0;i<total;++i){
        AEGP_LayerH l=nullptr;AEGP_ObjectType type{};
        host(layers->AEGP_GetCompLayerByIndex(comp,i,&l));
        host(layers->AEGP_GetLayerObjectType(l,&type));
        if(camera && type==AEGP_ObjectType_CAMERA)cameras.push_back(l);
        if(light && type==AEGP_ObjectType_LIGHT){
            AEGP_LightType kind{};
            host(s.LightSuite3()->AEGP_GetLightType(l,&kind));
            if(kind==AEGP_LightType_PARALLEL)lights.push_back(l);
        }
    }
    string cam,lit;
    for(int f=0;f<count;++f) {
        A_Time t{};
        t.scale=120000;t.value=A_long(std::llround(seconds(start)*t.scale))+f*4000;
        auto active=[&](const std::vector<AEGP_LayerH>& list,const char* what){
            for(auto l:list) {
                A_Boolean enabled=FALSE,on=FALSE;
                host(layers->AEGP_IsLayerVideoReallyOn(l,&enabled));
                host(layers->AEGP_IsVideoActive(l,AEGP_LTimeMode_CompTime,&t,&on));
                if(enabled && on)return l;
            }
            throw std::runtime_error("範囲の先頭から "+number(f)+" F に有効な"+what+"がありません。範囲または対象を変更してください");
        };
        auto get=[&](AEGP_LayerH l,AEGP_LayerStream stream){
            AEGP_StreamVal2 val{};
            host(s.StreamSuite6()->AEGP_GetLayerStreamValue(l,stream,AEGP_LTimeMode_CompTime,&t,FALSE,&val,nullptr));
            return val;
        };
        auto forward=[](const A_Matrix4& m){
            return number(m.mat[2][0])+","+number(-m.mat[2][1])+","+number(m.mat[2][2]);
        };
        if(camera) {
            auto l=active(cameras,"カメラ");
            A_Matrix4 m{};host(layers->AEGP_GetLayerToWorldXform(l,&t,&m));
            const double zoom=get(l,AEGP_LayerStream_ZOOM).one_d;
            check(zoom>0.,"カメラのズームを正の値に設定してください");
            const double fov=std::atan2(h*.5,zoom)*360./3.141592653589793;
            // A one-node or parented camera need not expose a point of interest.
            double radius=10.;
            AEGP_LayerH parent=nullptr;host(layers->AEGP_GetLayerParent(l,&parent));
            AEGP_StreamVal2 p{};
            if(!parent && !s.StreamSuite6()->AEGP_GetLayerStreamValue(l,AEGP_LayerStream_ANCHORPOINT,
                    AEGP_LTimeMode_CompTime,&t,FALSE,&p,nullptr)){
                radius=std::hypot(p.three_d.x-m.mat[3][0],p.three_d.y-m.mat[3][1],p.three_d.z-m.mat[3][2])/100.;
            }
            if(f)cam+=',';
            cam+="["+number((m.mat[3][0]-w*.5)/100.)+","+number((h*.5-m.mat[3][1])/100.)+","+
                  number(m.mat[3][2]/100.)+","+forward(m)+","+number(-m.mat[1][0])+","+
                  number(m.mat[1][1])+","+number(-m.mat[1][2])+","+number(fov)+","+number(radius)+"]";
        }
        if(light){
            auto l=active(lights,"平行ライト");
            A_Matrix4 m{};host(layers->AEGP_GetLayerToWorldXform(l,&t,&m));
            auto c=get(l,AEGP_LayerStream_COLOR).color;
            double scale=get(l,AEGP_LayerStream_INTENSITY).one_d*.01;
            if(f)lit+=',';
            lit+="["+forward(m)+","+number(c.redF*scale)+","+number(c.greenF*scale)+","+number(c.blueF*scale)+"]";
        }
    }
    return "{\"camera\":["+cam+"],\"lights\":["+lit+"]}";
}

inline Reply capture(AEGP_SuiteHandler& s,const string& command){
    std::string_view data=command;
    auto kind=token(data);
    if(kind=="M"){
        auto path=decodePath(token(data));
        return ask(path,9,{},data);
    }
    check(kind=="R","VMD の書き出し項目が無効です");
    int comp=integer(data),cam=integer(data,1),light=integer(data,1);
    check(data=="1"||data=="0","範囲が無効です");
    return ask(L"",9,",\"extract\":1",sample(s,comp,cam!=0,light!=0,data=="1"));
}
inline void writeNew(const wstring& output,const Reply& result) {
    check(suffix(output,L".vmd") && !result.data.empty(),"拡張子 .vmd で保存してください");
#ifdef __APPLE__
    check(absolutePath(output),"VMD の保存先が無効です");
    const string path=encode(output);
    auto tmp=path.substr(0,path.find_last_of('/')+1)+".MMDLink-XXXXXX";
    FileDescriptor file(mkstemp(tmp.data()));
    check(file.fd>=0,"VMD の保存先に書き込めません");
    size_t pos=0;
    while(pos<result.data.size()){
        auto n=::write(file.fd,result.data.data()+pos,result.data.size()-pos);
        if(n<0 && errno==EINTR)continue;
        if(n<=0)break;
        pos+=size_t(n);
    }
    if(pos!=result.data.size() || fsync(file.fd) || renamex_np(tmp.c_str(),path.c_str(),RENAME_EXCL)){
        unlink(tmp.c_str());
        throw std::runtime_error("VMD を保存できません。空き容量と新しいファイル名を確認してください");
    }
#else
    Handle file;
    file.value=CreateFileW(output.c_str(),GENERIC_WRITE|DELETE,0,nullptr,CREATE_NEW,FILE_ATTRIBUTE_NORMAL,nullptr);
    check(file.value!=INVALID_HANDLE_VALUE,"保存できません。書き込み可能な場所で、新しいファイル名を指定してください");
    DWORD n=0;
    if (!WriteFile(file.value,result.data.data(),DWORD(result.data.size()),&n,nullptr) ||
            n!=result.data.size() || !FlushFileBuffers(file.value)){
        FILE_DISPOSITION_INFO incomplete{TRUE};
        SetFileInformationByHandle(file.value,FileDispositionInfo,&incomplete,sizeof incomplete);
        throw std::runtime_error("VMD を最後まで書き込めませんでした。保存先の空き容量を確認してください");
    }
#endif
}
inline void save(AEGP_SuiteHandler& s,AEGP_PluginID id){
    string options=jsx(s,id,string(vmdexportScript)+"();");
    if(options=="cancel")return;
    auto output=chooseFile(s,id,motionFilter,true);
    if(output.empty())return;
    if(output.find(L'.',output.find_last_of(L"\\/")+1)==wstring::npos)output+=L".vmd";
    writeNew(output,capture(s,options));
}
}
