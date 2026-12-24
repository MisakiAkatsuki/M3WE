#pragma once
#include "Actions.hpp"
#include "SPSuites.h"
#include <deque>
#include "Scripts.h"
#include <map>
#include <utility>
#ifdef SM_MMD_IO
#include "Motion.hpp"
#endif

namespace project_link {
using namespace link3;
inline SPBasicSuite *basic=nullptr;
inline AEGP_PluginID plugin{};
inline AEGP_Command importProject=0;
#ifdef SM_MMD_IO
inline AEGP_Command importMotion=0,exportMotion=0;
#endif
// Leave AE's menu event handler before invoking a modal script.
struct FileRequest {
    AEGP_Command command{};
    AEGP_ProjectH project{};
};
inline FileRequest pendingFile;
inline void deferFile(AEGP_SuiteHandler& s,AEGP_Command command) {
    AEGP_ProjectH project=nullptr;
    host(s.ProjSuite6()->AEGP_GetProjectByIndex(0,&project));
    check(project && !pendingFile.command,"読み込み・書き出しの処理が終わってから、もう一度お試しください");
    pendingFile={command,project};
    auto err=s.UtilitySuite6()->AEGP_CauseIdleRoutinesToBeCalled();
    if(err){pendingFile={};host(err);}
}
inline void runFile(AEGP_SuiteHandler& s,AEGP_ProjectH project) {
    auto request=std::exchange(pendingFile,FileRequest{});
    try {
        check(project==request.project,"プロジェクトが変わったため、操作を中止しました");
#ifdef SM_MMD_IO
        if(request.command==exportMotion){motion_io::save(s,plugin);return;}
        if(request.command==importMotion){
            const auto file=chooseFile(s,plugin,motion_io::motionFilter);
            if(!file.empty())motion_io::load(s,plugin,file);
            return;
        }
#endif
        const auto file=chooseFile(s,plugin,isMmd?"MMD Project:*.pmm":"M3WE Project:*.m3we");
        if(file.empty())return;
        auto data=ask(file,5);
        string args=jsData(quote(encode(file)))+","+jsData(data.text())+","+quote(brand);
        jsx(s,plugin,string(projectScript)+"("+args+");");
    }catch(const std::exception& e){
        s.UtilitySuite6()->AEGP_ReportInfo(plugin,local(e.what()).c_str());
    }
}
inline A_Err handle(AEGP_GlobalRefcon,AEGP_CommandRefcon,AEGP_Command cmd,AEGP_HookPriority,
                    A_Boolean already,A_Boolean *handled) {
    if(already)return A_Err_NONE;
    if(cmd!=importProject
#ifdef SM_MMD_IO
        && cmd!=importMotion && cmd!=exportMotion
#endif
    )return A_Err_NONE;
    *handled=TRUE;
    try {
        if(pendingFile.command)return A_Err_NONE;
        AEGP_SuiteHandler s(basic);
        deferFile(s,cmd);
    } catch(const std::exception &e){
        try{
            AEGP_SuiteHandler s(basic);
            s.UtilitySuite6()->AEGP_ReportInfo(plugin,local(e.what()).c_str());
        } catch(...) {}
    } catch(...) {return A_Err_GENERIC;}
    return A_Err_NONE;
}
inline A_Err menu(AEGP_GlobalRefcon,AEGP_UpdateMenuRefcon,AEGP_WindowType) {
    try {
        AEGP_SuiteHandler s(basic);
#ifdef SM_MMD_IO
        host(s.CommandSuite1()->AEGP_EnableCommand(importMotion));
        host(s.CommandSuite1()->AEGP_EnableCommand(exportMotion));
#endif
        return s.CommandSuite1()->AEGP_EnableCommand(importProject);
    }catch(...){return A_Err_GENERIC;}
}
struct Job {
    A_long comp,layer,source;
    wstring path;
    string query;
    double begin,interval,stop;
};
// Only the UI thread submits commands and services the idle hook. AE may
// reenter an idle hook from a script, so never hold a queue reference in JSX.
inline std::deque<Job> jobs;
inline SPAPI A_Err submit(const Action* a) {
    if(!a || !a->path || jobs.size()>=16)return A_Err_GENERIC;
    try {
        jobs.push_back({a->comp,a->layer,a->source,a->path,a->query?a->query:"",
                        a->begin,a->interval,a->stop});
        return A_Err_NONE;
    }catch(...){return A_Err_GENERIC;}
}
inline void registerActions(SPBasicSuite* sp) {
    static const Actions api{submit};
    const void* raw=nullptr;
    host(sp->AcquireSuite(kSPSuitesSuite,kSPSuitesSuiteVersion,&raw));
    auto suites=static_cast<const SPSuitesSuite*>(raw);
    SPSuiteRef ref=nullptr;
    auto err=suites->AddSuite(kSPRuntimeSuiteList,nullptr,actionName,actionVersion,1,&api,&ref);
    sp->ReleaseSuite(kSPSuitesSuite,kSPSuitesSuiteVersion);
    host(err);
}
inline bool attached(AEGP_SuiteHandler& s,AEGP_ProjectH proj,const Job& job) {
    auto items=s.ItemSuite9();
    AEGP_ItemH item=nullptr;
    host(items->AEGP_GetFirstProjItem(proj,&item));
    while(item){
        A_long id=0;
        host(items->AEGP_GetItemID(item,&id));
        if(id==job.comp){
            AEGP_CompH c=nullptr;
            AEGP_LayerH layer=nullptr;
            AEGP_ItemH source=nullptr;
            auto l=s.LayerSuite9();
            if(s.CompSuite12()->AEGP_GetCompFromItem(item,&c) || !c ||
               l->AEGP_GetLayerFromLayerID(c,job.layer,&layer) || !layer ||
               l->AEGP_GetLayerSourceItem(layer,&source) || !source)return false;
            host(items->AEGP_GetItemID(source,&id));
            return id==job.source && footage(s,source)==job.path;
        }
        AEGP_ItemH next=nullptr;
        host(items->AEGP_GetNextProjItem(proj,item,&next));
        item=next;
    }
    return false;
}
inline void runAction(AEGP_SuiteHandler& s,AEGP_ProjectH proj) {
    auto job=std::move(jobs.front());
    jobs.pop_front();
    try {
        check(attached(s,proj,job),"リンク先が変更されたため、操作を中止しました");
        if(job.query.empty()){
            check(jsx(s,plugin,string(refreshScript)+"("+number(job.source)+","+quote(brand)+");")=="updated",
                  "再読み込みできません。レンダリングを停止してリンク先を確認してください");
            return;
        }
        auto data=ask(job.path,3,job.query);
        jsx(s,plugin,string(rigScript)+"("+jsData(data.text())+","+number(job.comp)+","+
            number(job.begin)+","+number(job.interval)+","+number(job.stop)+","+quote(brand)+");");
    }catch(const std::exception& e){
        s.UtilitySuite6()->AEGP_ReportInfo(plugin,local(e.what()).c_str());
    }
}
struct Watch {
    wstring path;
    uint64_t stamp=0, pending=0;
    size_t seen=0;
};
inline uint64_t stamp(const wstring& name) {
#ifdef __APPLE__
    if(!absolutePath(name))return 0;
    auto path=encode(name);
    struct stat meta{};
    struct statfs fs{};
    if(lstat(path.c_str(),&meta) || !S_ISREG(meta.st_mode) || !meta.st_size ||
       statfs(path.c_str(),&fs) || !(fs.f_flags&MNT_LOCAL))return 0;
    return uint64_t(meta.st_mtimespec.tv_sec)*1000000000+meta.st_mtimespec.tv_nsec;
#else
    if(name.size()<4 || name[1]!=L':' || GetDriveTypeW(name.substr(0,3).c_str())==DRIVE_REMOTE) return 0;
    WIN32_FILE_ATTRIBUTE_DATA meta{};
    if(!GetFileAttributesExW(name.c_str(),GetFileExInfoStandard,&meta) || !meta.nFileSizeLow)return 0;
    return (uint64_t(meta.ftLastWriteTime.dwHighDateTime)<<32)|meta.ftLastWriteTime.dwLowDateTime;
#endif
}
// File updates run on AE's idle thread. Wait for an unchanged timestamp on
// consecutive polls, so a project still being written never replaces footage.
inline A_Err poll(AEGP_GlobalRefcon,AEGP_IdleRefcon,A_long*) {
    static std::map<A_long,Watch> files;
    static size_t pass=0;
    static uint64_t due=0;
    auto now=ticks();
    static bool inIdle=false;
    if(inIdle || (!pendingFile.command && jobs.empty() && now<due))return A_Err_NONE;
    struct IdleGuard { ~IdleGuard(){inIdle=false;} } guard;
    inIdle=true;
    try {
        AEGP_SuiteHandler s(basic);
        A_Boolean available=FALSE,noUI=FALSE;
        auto utility=s.UtilitySuite6();
        // A noninteractive host may keep a disabled main window for its entire
        // lifetime. Only a disabled, interactive host indicates a modal dialog.
        if(utility->AEGP_IsScriptingAvailable(&available) || !available)return A_Err_NONE;
#ifdef __APPLE__
        if(!utility->AEGP_GetSuppressInteractiveUI(&noUI) && !noUI && NSApp.modalWindow)
            return A_Err_NONE;
#else
        HWND frame=nullptr;
        if(!utility->AEGP_GetSuppressInteractiveUI(&noUI) && !noUI &&
           !utility->AEGP_GetMainHWND(&frame) && frame && !IsWindowEnabled(frame))
            return A_Err_NONE;
#endif
        AEGP_ProjectH proj=nullptr;
        A_long count=0;
        auto projects=s.ProjSuite6();
        if(projects->AEGP_GetNumProjects(&count) || !count ||
            projects->AEGP_GetProjectByIndex(0,&proj) || !proj){files.clear();jobs.clear();pendingFile={};return A_Err_NONE;}
        if(pendingFile.command) {
            runFile(s,proj);
            if(!jobs.empty() || pendingFile.command)utility->AEGP_CauseIdleRoutinesToBeCalled();
            return A_Err_NONE;
        }
        if(!jobs.empty()) {
            runAction(s,proj);
            if(!jobs.empty())utility->AEGP_CauseIdleRoutinesToBeCalled();
            return A_Err_NONE;
        }
        due=now+1000;
        AEGP_ItemH item=nullptr;
        auto items=s.ItemSuite9();
        if(items->AEGP_GetFirstProjItem(proj,&item))return A_Err_NONE;
        ++pass;
        std::vector<A_long> changed;
        while(item){
            AEGP_ItemH next=nullptr;
            host(items->AEGP_GetNextProjItem(proj,item,&next));
            auto material=asset(s,item);
            auto& path=material.path;
            if(extension(path)) {
                A_long id=0;
                host(items->AEGP_GetItemID(item,&id));
                auto& w=files[id];
                w.seen=pass;
                auto t=stamp(path);
                for(const auto& motion:material.motions){
                    auto value=stamp(motion);
                    if(!value){t=0;break;}
                    if(t)t^=value+0x9e3779b97f4a7c15ULL+(t<<6)+(t>>2);
                }
                if(path!=w.path){ w.path=path;w.stamp=t;w.pending=0; }
                else if(!t || t==w.stamp)w.pending=0;
                else if(t!=w.pending)w.pending=t;
                else if(signature(path))changed.push_back(id);
            }
            item=next;
        }
        std::erase_if(files,[](const auto& entry){return entry.second.seen!=pass;});
        for(auto id:changed){
            auto &w=files[id];
            if(jsx(s,plugin,string(refreshScript)+"("+number(id)+","+quote(brand)+");")=="updated"){
                w.stamp=w.pending;w.pending=0;
            }
        }
    }catch(...){due=ticks()+4000;}
    return A_Err_NONE;
}
inline void init(SPBasicSuite *sp,AEGP_PluginID id){
    basic=sp;plugin=id;
    AEGP_SuiteHandler s(sp);
    host(s.CommandSuite1()->AEGP_GetUniqueCommand(&importProject));
    registerActions(sp);
    host(s.CommandSuite1()->AEGP_InsertMenuCommand(importProject,isMmd?"MMD Project (.pmm)...":"M3WE Project (.m3we)...",AEGP_Menu_IMPORT,AEGP_MENU_INSERT_AT_BOTTOM));
    auto reg=s.RegisterSuite5();
#ifdef SM_MMD_IO
    host(s.CommandSuite1()->AEGP_GetUniqueCommand(&importMotion));
    host(s.CommandSuite1()->AEGP_GetUniqueCommand(&exportMotion));
    host(s.CommandSuite1()->AEGP_InsertMenuCommand(importMotion,"MMD Motion (.vmd)...",AEGP_Menu_IMPORT,AEGP_MENU_INSERT_AT_BOTTOM));
    host(s.CommandSuite1()->AEGP_InsertMenuCommand(exportMotion,"MMD Motion (.vmd)...",AEGP_Menu_EXPORT,AEGP_MENU_INSERT_AT_BOTTOM));
    host(reg->AEGP_RegisterCommandHook(id,AEGP_HP_BeforeAE,importMotion,handle,nullptr));
    host(reg->AEGP_RegisterCommandHook(id,AEGP_HP_BeforeAE,exportMotion,handle,nullptr));
#endif
    host(reg->AEGP_RegisterCommandHook(id,AEGP_HP_BeforeAE,importProject,handle,nullptr));
    host(reg->AEGP_RegisterUpdateMenuHook(id,menu,nullptr));
    host(reg->AEGP_RegisterIdleHook(id,poll,nullptr));
}
}
