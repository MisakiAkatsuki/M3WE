#pragma once
// M3WE local renderer protocol. Document paths are JSON data, not commands.
#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef __APPLE__
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#ifdef SM_MMD_IO
#include <shellapi.h>
#endif
#endif
#include <algorithm>
#include <array>
#include <atomic>
#include <memory>
#include <charconv>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <mutex>
#include <stdexcept>
#include <string>
#include <string_view>
#include <vector>
#ifdef __APPLE__
#include <sstream>
#include <iomanip>
#include "../macos/Platform.hpp"
#elif !defined(SM_MMD_IO)
#pragma comment(lib, "Advapi32.lib")
#endif

namespace link3 {
using std::string;
using std::wstring;

#ifdef SM_MMD_IO
inline constexpr bool isMmd=true;
inline constexpr const char* brand="MMD";
inline constexpr const char* effectName="MMD Link";
inline constexpr const char* matchName="SM MMD Importer";
inline constexpr std::wstring_view prefix=L"MMD: ";
#else
inline constexpr bool isMmd=false;
inline constexpr const char* brand="M3WE";
inline constexpr const char* effectName="M3WE Link";
inline constexpr const char* matchName="SM M3WE";
inline constexpr std::wstring_view prefix=L"M3WE: ";
#endif

inline void check(bool ok, const char *what) { if (!ok) throw std::runtime_error(what); }
#ifndef __APPLE__
inline wstring unicode(std::string_view text) {
    if (text.empty()) return {};
    int size = MultiByteToWideChar(CP_UTF8,MB_ERR_INVALID_CHARS,text.data(),int(text.size()),nullptr,0);
    check(size>0,"UTF-8 が無効です");
    wstring out(size,L'\0');
    MultiByteToWideChar(CP_UTF8,MB_ERR_INVALID_CHARS,text.data(),int(text.size()),out.data(),size);
    return out;
}
inline string encode(std::wstring_view text, UINT page=CP_UTF8) {
    if (text.empty()) return {};
    int size = WideCharToMultiByte(page,0,text.data(),int(text.size()),nullptr,0,nullptr,nullptr);
    check(size>0,"ファイル名を変換できません");
    string out(size,'\0');
    WideCharToMultiByte(page,0,text.data(),int(text.size()),out.data(),size,nullptr,nullptr);
    return out;
}
inline bool absolutePath(std::wstring_view path){
    return path.size()>=4 && path[1]==L':' && (path[2]==L'\\' || path[2]==L'/');
}
inline uint64_t ticks(){return GetTickCount64();}
#endif
inline string quote(std::string_view s) {
    string q="\"";
    for(unsigned char c : s) {
        if (c=='"' || c=='\\') q+='\\';
        if(c<32) {
            static constexpr char hex[]="0123456789abcdef";
            q+="\\u00"; q+=hex[c>>4]; q+=hex[c&15];
        } else q+=char(c);
    }
    return q+'"';
}
template<class N> string number(N v) {
    check(std::isfinite(double(v)),"数値が無効です");
#ifdef __APPLE__
    // Floating-point to_chars is unavailable on macOS 13.0–13.2.
    if constexpr(std::is_floating_point_v<N>){
        std::ostringstream out;
        out.imbue(std::locale::classic());
        out<<std::setprecision(std::numeric_limits<N>::max_digits10)<<v;
        return out.str();
    }else
#endif
    {
    std::array<char,64> b{};
    auto end = std::to_chars(b.data(),b.data()+b.size(),v);
    check(end.ec==std::errc{},"数値が大きすぎます");
    return string(b.data(),end.ptr);
    }
}
inline bool suffix(const wstring& path,std::wstring_view ext){
#ifdef __APPLE__
    return path.size()>ext.size() && !wcsncasecmp(path.data()+path.size()-ext.size(),ext.data(),ext.size());
#else
    return path.size()>ext.size() && !_wcsnicmp(path.data()+path.size()-ext.size(),ext.data(),ext.size());
#endif
}
inline bool extension(const wstring& path) { return suffix(path,isMmd?L".pmm":L".m3we"); }
#ifdef __APPLE__
inline bool signature(const wstring& path) {
    if(!extension(path) || !absolutePath(path))return false;
    FileDescriptor file(::open(encode(path).c_str(),O_RDONLY|O_CLOEXEC|O_NOFOLLOW|O_NONBLOCK));
    struct stat attrs{};
    char magic[8]{};
    return file.fd>=0 && !fstat(file.fd,&attrs) && S_ISREG(attrs.st_mode) &&
           ::read(file.fd,magic,sizeof magic)==sizeof magic &&
           !memcmp(magic,isMmd?"Polygon ":"M3WE\r\n\x1a\n",8);
}
#else
// Use the exact local file from the installer's App Paths registration. Never
// look on PATH, in the current directory, or beside an untrusted project.
inline wstring moduleDirectory(){
    static const int address=1;
    HMODULE module=nullptr;
    check(GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS|GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
          reinterpret_cast<LPCWSTR>(&address),&module)!=0,"プラグインの場所を確認してください");
    wstring name(32768,L'\0');
    auto n=GetModuleFileNameW(module,name.data(),DWORD(name.size()));
    check(n>0 && n<name.size(),"プラグインのパスが無効です");
    name.resize(n);
    return name.substr(0,name.find_last_of(L"\\/")+1);
}
inline wstring executable(){
#ifdef SM_MMD_IO
    return moduleDirectory()+L"MMDFileHost.exe";
#else
    constexpr auto key=LR"(Software\Microsoft\Windows\CurrentVersion\App Paths\M3WE.exe)";
    for(auto root : {HKEY_CURRENT_USER,HKEY_LOCAL_MACHINE}){
        wstring path(32768,L'\0');
        DWORD size=DWORD(path.size()*sizeof(wchar_t));
        if(RegGetValueW(root,key,nullptr,RRF_RT_REG_SZ,nullptr,path.data(),&size)!=ERROR_SUCCESS) continue;
        path.resize(wcslen(path.c_str()));
        if(path.size()<4 || path[1]!=L':' || path[2]!=L'\\' || !suffix(path,L"\\M3WE.exe")
            || path.find(L'"')!=wstring::npos || path.find(L"..\\")!=wstring::npos) continue;
        DWORD attrs=GetFileAttributesW(path.c_str());
        if(attrs!=INVALID_FILE_ATTRIBUTES && !(attrs&FILE_ATTRIBUTE_DIRECTORY)) return path;
    }
    const auto local=moduleDirectory()+L"M3WE.exe";
    DWORD attrs=GetFileAttributesW(local.c_str());
    check(attrs!=INVALID_FILE_ATTRIBUTES && !(attrs&FILE_ATTRIBUTE_DIRECTORY),
          "M3WE が見つかりません。M3WE をインストールしてから読み込んでください。 / Install M3WE before importing this project.");
    return local;
#endif
}
inline bool signature(const wstring& path) {
    if(!extension(path)) return false;
    HANDLE file=CreateFileW(path.c_str(),GENERIC_READ,FILE_SHARE_READ|FILE_SHARE_WRITE|FILE_SHARE_DELETE,nullptr,
                            OPEN_EXISTING,FILE_ATTRIBUTE_NORMAL,nullptr);
    if(file==INVALID_HANDLE_VALUE) return false;
    char magic[8]{}; DWORD n=0;
    bool yes=ReadFile(file,magic,sizeof magic,&n,nullptr) && n==8 && !memcmp(magic,isMmd?"Polygon ":"M3WE\r\n\x1a\n",8);
    CloseHandle(file);
    return yes;
}

struct Handle {
    HANDLE value=nullptr;
    Handle()=default;
    Handle(const Handle&)=delete;
    void reset(HANDLE p=nullptr) noexcept {
        if(value && value!=INVALID_HANDLE_VALUE) CloseHandle(value);
        value=p;
    }
    ~Handle() { reset(); }
};
#endif
struct Header {
    uint32_t magic,kind,w,h,fps,frames,rate,bytes;
};
static_assert(sizeof(Header)==32);
// The pipe carries only a descriptor, scoped to the worker session.
// handle identifies a Windows resource or a one-based Metal slot.
struct SharedDesc {
    uint64_t handle, generation, luid, allocation, capacity;
    uint32_t pitch, backend;
};
static_assert(sizeof(SharedDesc)==48);
#ifdef __APPLE__
} // namespace link3
#include "../macos/Worker.hpp"
namespace link3 {
#else
struct SharedFrame {
    static constexpr size_t perWorker=3; // current plus at most two pending
    SharedDesc desc{};
    Handle local;
    uint64_t session=0, luid=0;
    size_t lane=0, slot=0;
    int width=0, height=0;
    size_t index() const {return lane*perWorker+slot;}
    bool valid() const {return local.value!=nullptr;}
    void accept(HANDLE child,uint64_t processSession,const Header& head,const SharedDesc& data){
        const uint64_t row=(uint64_t(width)*4+255)&~uint64_t(255);
        check(width>0 && height>0 && head.w==width && head.h==height && data.handle &&
              data.handle!=UINT64_MAX && data.generation && data.luid==luid &&
              (data.backend==1 || data.backend==2) && data.pitch==row &&
              data.capacity==row*height && data.capacity<=256ull*1024*1024 &&
              data.allocation>=data.capacity && data.allocation<=512ull*1024*1024,
              "GPU の共有画像が無効です");
        if(local.value){
            check(session==processSession && !memcmp(&data,&desc,sizeof data),
                  "調整レイヤーの処理中に共有画像が変更されました");
            return;
        }
        check(DuplicateHandle(child,reinterpret_cast<HANDLE>(data.handle),GetCurrentProcess(),
              &local.value,0,FALSE,DUPLICATE_SAME_ACCESS)!=FALSE,"共有画像のハンドルを取得できません");
        desc=data;
        session=processSession;
    }
};
#endif
struct Reply {
    std::shared_ptr<SharedFrame> shared;
    Header head{};
    std::vector<unsigned char> data;
    string text() const {return string(data.begin(),data.end());}
    void image(uint32_t width,uint32_t height) const {
        check((head.kind==1 || head.kind==7) && head.w==width && head.h==height &&
              (shared ? shared->valid() : data.size()==uint64_t(width)*height*4),"画像サイズが一致しません");
    }
};

#ifdef __APPLE__
class Client : private MacWorker {
#else
class Client {
    Handle process,send,receive;
    inline static std::atomic<uint64_t> nextSession{1};
    uint64_t session=0;
    void close() noexcept {
        // EOF is the worker's shutdown signal. Never wait in a DLL destructor.
        send.reset(); receive.reset(); process.reset();
    }
    void start() {
        if(process.value && WaitForSingleObject(process.value,0)==WAIT_TIMEOUT) return;
        close();
        SECURITY_ATTRIBUTES sa{sizeof(sa),nullptr,TRUE};
        Handle childIn,childOut,sink,thread;
        check(CreatePipe(&childIn.value,&send.value,&sa,0) &&
              CreatePipe(&receive.value,&childOut.value,&sa,1024*1024),"描画用パイプを作成できません");
        check(SetHandleInformation(send.value,HANDLE_FLAG_INHERIT,0) &&
              SetHandleInformation(receive.value,HANDLE_FLAG_INHERIT,0),"パイプの権限を設定できません");
        sink.value=CreateFileW(L"NUL",GENERIC_WRITE,FILE_SHARE_READ|FILE_SHARE_WRITE,&sa,OPEN_EXISTING,0,nullptr);
        check(sink.value!=INVALID_HANDLE_VALUE,"診断出力を準備できません");
        STARTUPINFOEXW si{};
        si.StartupInfo.cb=sizeof si;
        si.StartupInfo.dwFlags=STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput=childIn.value;
        si.StartupInfo.hStdOutput=childOut.value;
        si.StartupInfo.hStdError=sink.value;
        SIZE_T bytes=0;
        InitializeProcThreadAttributeList(nullptr,1,0,&bytes);
        std::vector<unsigned char> attrs(bytes);
        si.lpAttributeList=reinterpret_cast<PPROC_THREAD_ATTRIBUTE_LIST>(attrs.data());
        HANDLE inherits[]{childIn.value,childOut.value,sink.value};
        PROCESS_INFORMATION pi{};
        const auto program=executable();
        wstring cmd=L"\""+program+L"\" --ae-worker";
        check(InitializeProcThreadAttributeList(si.lpAttributeList,1,0,&bytes),"描画プロセスを準備できません");
        bool ok=UpdateProcThreadAttribute(si.lpAttributeList,0,PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                 inherits,sizeof inherits,nullptr,nullptr) &&
            CreateProcessW(program.c_str(),cmd.data(),nullptr,nullptr,TRUE,CREATE_NO_WINDOW|EXTENDED_STARTUPINFO_PRESENT,
                           nullptr,nullptr,&si.StartupInfo,&pi);
        DeleteProcThreadAttributeList(si.lpAttributeList);
        check(ok,isMmd?"プラグインと同じ場所に MMDFileHost.exe が必要です":"M3WEの描画処理を起動できません。M3WE.exe の場所を確認してください");
        thread.value=pi.hThread; process.value=pi.hProcess;
        session=nextSession.fetch_add(1,std::memory_order_relaxed);
    }
    void read(void *bytes, size_t count, ULONGLONG end) {
        auto p=static_cast<BYTE*>(bytes);
        while(count>0) {
            DWORD n=0;
            check(PeekNamedPipe(receive.value,nullptr,0,nullptr,&n,nullptr),"描画処理が終了しました");
            if(!n) {
                check(GetTickCount64()<end,"ファイルの処理がタイムアウトしました");
                Sleep(1); continue;
            }
            check(ReadFile(receive.value,p,DWORD(std::min<size_t>(n,count)),&n,nullptr) && n,"描画結果を読み取れません");
            count-=n;p+=n;
        }
    }
#endif
    std::mutex lock;
public:
    Reply ask(const wstring& path,int op,const string& fields,std::string_view input,
              const std::shared_ptr<SharedFrame>& shared={}) {
        if(isMmd && op>=7)check(suffix(path,L".vmd")||(op==9 && path.empty()),"VMD ファイルを指定してください");
        else check(extension(path),isMmd?"PMM レイヤーを選択してください":"M3WEプロジェクトのレイヤーを選択してください");
        check(input.size()<=128*1024*1024,"データが大きすぎます。範囲を短くしてください");
        string line="{\"path\":"+quote(encode(path))+",\"op\":"+number(op)+fields;
        if(shared){
            check((op==1 || op==6) && input.empty(),"GPU 転送の種類が不正です");
            line+=",\"gpu\":{\"luid\":"+number(shared->luid)+",\"slot\":"+number(shared->slot)+
                  ",\"input\":"+number(shared->desc.generation)+"}";
        }
        if(!input.empty())line+=",\"payload\":"+number(input.size());
        line+="}\n";
        check(line.size()<=256*1024,"リクエストが長すぎます");
        std::lock_guard guard(lock);
        Reply r;
        try {
#ifdef __APPLE__
            start(bool(shared));
#else
            start();
#endif
            if(shared && shared->session)check(shared->session==session,"描画プロセスが切り替わりました");
#ifdef __APPLE__
            auto end=ticks()+(op==3?300000:90000);
            write(line,end);
            write(input,end);
#else
            DWORD n=0;
            check(WriteFile(send.value,line.data(),DWORD(line.size()),&n,nullptr) && n==line.size(),"ファイル処理を開始できません");
            if(!input.empty())check(WriteFile(send.value,input.data(),DWORD(input.size()),&n,nullptr) && n==input.size(),"入力データを渡せません");
            auto end=GetTickCount64()+(op==3?300000:90000);
#endif
            read(&r.head,sizeof(Header),end);
            check(r.head.magic==0x314c334d && r.head.bytes<=128*1024*1024,"応答形式が無効です");
            if(shared && r.head.kind!=255) {
                check(r.head.kind==(0x80000000u | (op==6?7u:1u)) && r.head.bytes==sizeof(SharedDesc),
                      "共有画像の応答形式が違います");
                SharedDesc desc{};
                read(&desc,sizeof desc,end);
#ifdef __APPLE__
                shared->accept(memory,session,r.head,desc);
#else
                shared->accept(process.value,session,r.head,desc);
#endif
                r.head.kind&=0x7fffffffu;
                r.shared=shared;
            }else{
                r.data.resize(r.head.bytes);
                read(r.data.data(),r.data.size(),end);
            }
        } catch(...) { close(); throw; }
        if(r.head.kind==255) throw std::runtime_error(r.text());
        check(r.head.kind==uint32_t(op<3?op:op+1) && r.head.w && r.head.h && r.head.fps && r.head.frames,
              "応答内容が無効です");
        return r;
    }
};
inline Reply ask(const wstring& path,int op=0,const string& fields={},std::string_view input={}) {
    static Client client;
    return client.ask(path,op,fields,input);
}
inline string frame(int w,int h,double seconds) {
    return ",\"time\":"+number(seconds)+",\"w\":"+number(w)+",\"h\":"+number(h);
}
inline void edit(const wstring& path) {
#ifdef __APPLE__
    check(signature(path),"元のファイルが見つかりません");
    NSURL *url=[NSURL fileURLWithPath:nativeString(path)];
    if(isMmd){
        [NSWorkspace.sharedWorkspace activateFileViewerSelectingURLs:@[url]];
    }else{
        NSURL *app=[NSURL fileURLWithPath:editorPath() isDirectory:YES];
        [NSWorkspace.sharedWorkspace openURLs:@[url] withApplicationAtURL:app
            configuration:NSWorkspaceOpenConfiguration.configuration completionHandler:nil];
    }
#elif defined(SM_MMD_IO)
    check(signature(path),"PMM ファイルが見つかりません");
    const auto dir=path.substr(0,path.find_last_of(L"\\/"));
    check(reinterpret_cast<INT_PTR>(ShellExecuteW(nullptr,L"open",dir.c_str(),nullptr,nullptr,SW_SHOWNORMAL))>32,"フォルダーを開けません");
#else
    check(signature(path) && path.find(L'"')==wstring::npos,"元のM3WEプロジェクトが見つかりません");
    const auto program=executable();
    wstring cmd=L"\""+program+L"\" \""+path+L"\"";
    STARTUPINFOW si{sizeof(si)};
    PROCESS_INFORMATION pi{};
    check(CreateProcessW(program.c_str(),cmd.data(),nullptr,nullptr,FALSE,0,nullptr,nullptr,&si,&pi),"M3WEを起動できません");
    CloseHandle(pi.hThread);CloseHandle(pi.hProcess);
#endif
}
} // namespace link3
