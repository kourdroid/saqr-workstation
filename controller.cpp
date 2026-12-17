#include <windows.h>
#include <tlhelp32.h>
#include <shellapi.h>
#include <algorithm>
#include <cstdio>
#include <fstream>
#include <map>
#include <string>
#include <vector>
using std::wstring;
using Paths = std::vector<wstring>;

struct Handle {
    HANDLE h;
    explicit Handle(HANDLE value=nullptr):h(value){}
    Handle(const Handle&)=delete;
    Handle(Handle&& other) noexcept:h(other.h){other.h=nullptr;}
    ~Handle(){if(h && h!=INVALID_HANDLE_VALUE) CloseHandle(h);}
    explicit operator bool() const {return h && h!=INVALID_HANDLE_VALUE;}
    bool alive() const {return WaitForSingleObject(h,0)==WAIT_TIMEOUT;}
};

wstring image(HANDLE process) {
    wchar_t buf[4096];
    DWORD n=std::size(buf);
    return QueryFullProcessImageNameW(process,0,buf,&n) ? wstring(buf,n) : L"";
}
const wstring self=image(GetCurrentProcess());
const wstring dir=self.substr(0,self.find_last_of(L'\\')+1);
bool contains(const Paths& paths,const wstring& value){
    return !value.empty() && std::any_of(paths.begin(),paths.end(),[&](const auto& path){
        return CompareStringOrdinal(path.c_str(),-1,value.c_str(),-1,TRUE)==CSTR_EQUAL;
    });
}
Paths readPaths(const wchar_t* file){
    Paths list;
    std::ifstream input((dir+file).c_str());
    std::string line;
    while(std::getline(input,line)){
        if(line.compare(0,3,"\xef\xbb\xbf")==0) line.erase(0,3);
        if(line.empty() || line.front()=='#') continue;
        wchar_t path[4096],expanded[4096];
        if(!MultiByteToWideChar(CP_UTF8,MB_ERR_INVALID_CHARS,line.c_str(),-1,path,std::size(path))) continue;
        DWORD len=ExpandEnvironmentStringsW(path,expanded,std::size(expanded));
        if(len>=5 && len<=std::size(expanded) && expanded[1]==L':' && expanded[2]==L'\\')
            list.emplace_back(expanded);
    }
    return list;
}
wstring foreground(){
    DWORD pid=0;
    GetWindowThreadProcessId(GetForegroundWindow(),&pid);
    Handle p(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,FALSE,pid));
    return p ? image(p.h) : L"";
}
bool shouldYield(const Paths& games,const wstring& front,bool paused){
    return !paused && contains(games,front);
}

// Hold actual thread handles, so an exited thread's ID can never redirect a restore.
// Thread priority leaves the priority class of future child processes unchanged.
class Policy {
    Paths workers,names;
    std::map<DWORD,Handle> changed;
    std::map<DWORD,Handle> overridden;
public:
    explicit Policy(Paths paths):workers(std::move(paths)){
        for(auto& p:workers) names.push_back(p.substr(p.find_last_of(L'\\')+1));
    }
    size_t count() const {return changed.size();}
    void restore(){
        overridden.clear();
        for(auto i=changed.begin();i!=changed.end();){
            auto& thread=i->second;
            if(thread.alive()){
                int level=GetThreadPriority(thread.h);
                if(level==THREAD_PRIORITY_ERROR_RETURN ||
                   (level==THREAD_PRIORITY_BELOW_NORMAL && !SetThreadPriority(thread.h,THREAD_PRIORITY_NORMAL))){
                    ++i; continue; // try again on the next tick
                }
            }
            i=changed.erase(i);
        }
    }
    ~Policy(){restore();}
    void scan(const wstring& game,DWORD onlyPid=0){
        for(auto i=overridden.begin();i!=overridden.end();){
            if(!i->second.alive()) i=overridden.erase(i); else ++i;
        }
        for(auto i=changed.begin();i!=changed.end();){
            if(!i->second.alive()){i=changed.erase(i);continue;}
            auto level=GetThreadPriority(i->second.h);
            if(level!=THREAD_PRIORITY_BELOW_NORMAL && level!=THREAD_PRIORITY_ERROR_RETURN){
                overridden.emplace(i->first,std::move(i->second));
                i=changed.erase(i);
            } else ++i;
        }
        DWORD session=0;
        if(!ProcessIdToSessionId(GetCurrentProcessId(),&session)) return;
        Handle snapshot(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS|TH32CS_SNAPTHREAD,0));
        if(!snapshot) return;
        PROCESSENTRY32W pe{};
        pe.dwSize=sizeof(pe);
        std::map<DWORD,Handle> eligible;
        for(BOOL ok=Process32FirstW(snapshot.h,&pe); ok; ok=Process32NextW(snapshot.h,&pe)){
            DWORD pid=pe.th32ProcessID,other=0;
            if(onlyPid && pid!=onlyPid) continue;
            if(pid==GetCurrentProcessId() || !contains(names,pe.szExeFile) ||
               !ProcessIdToSessionId(pid,&other) || other!=session) continue;
            Handle p(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION|SYNCHRONIZE,FALSE,pid));
            if(!p || GetPriorityClass(p.h)!=NORMAL_PRIORITY_CLASS) continue;
            auto path=image(p.h);
            if(contains(workers,path) && !contains({game},path)) eligible.emplace(pid,std::move(p));
        }
        THREADENTRY32 te{};
        te.dwSize=sizeof(te);
        for(BOOL ok=Thread32First(snapshot.h,&te);ok;ok=Thread32Next(snapshot.h,&te)){
            DWORD tid=te.th32ThreadID,pid=te.th32OwnerProcessID;
            auto owner=eligible.find(pid);
            if(owner==eligible.end() || changed.count(tid) || overridden.count(tid)) continue;
            Handle t(OpenThread(THREAD_QUERY_INFORMATION|THREAD_SET_INFORMATION|SYNCHRONIZE,FALSE,tid));
            if(!t || GetProcessIdOfThread(t.h)!=pid || !owner->second.alive() ||
               GetThreadPriority(t.h)!=THREAD_PRIORITY_NORMAL) continue;
            auto inserted=changed.emplace(tid,std::move(t));
            if(!SetThreadPriority(inserted.first->second.h,THREAD_PRIORITY_BELOW_NORMAL))
                changed.erase(inserted.first);
        }
    }
};

#ifndef TEST
const Paths games=readPaths(L"games.txt");
Policy policy(readPaths(L"workers.txt"));
bool paused=false;
wstring active;
ULONGLONG nextScan=0;
NOTIFYICONDATAW icon{};
const UINT trayMsg=WM_APP+1;
const UINT taskbar=RegisterWindowMessageW(L"TaskbarCreated");
void refresh(bool add=false){
    auto front=foreground();
    if(!shouldYield(games,front,paused)){
        if(!active.empty() || policy.count()) policy.restore();
        active.clear();
    }else if(active!=front || GetTickCount64()>=nextScan){
        if(active!=front) policy.restore();
        active=front;
        policy.scan(active);
        nextScan=GetTickCount64()+5000;
    }
    MEMORYSTATUSEX m{};m.dwLength=sizeof(m);GlobalMemoryStatusEx(&m);
    auto state=policy.count() && active.empty() ? L"Restoring" : paused ? L"Paused" :
               !active.empty() ? L"Game" : games.empty() ? L"No games configured" : L"Ready";
    wchar_t tip[128];
    swprintf(tip,std::size(tip),L"Workstation | %ls | %zu threads lowered | %.1f GiB available",
             state,policy.count(),m.ullAvailPhys/1073741824.0);
    if(!add && !wcscmp(tip,icon.szTip)) return;
    wcscpy(icon.szTip,tip);
    icon.hIcon=LoadIconW(nullptr,active.empty()?IDI_APPLICATION:IDI_INFORMATION);
    if(!Shell_NotifyIconW(add?NIM_ADD:NIM_MODIFY,&icon)) icon.szTip[0]=0;
}
LRESULT CALLBACK window(HWND w,UINT msg,WPARAM wp,LPARAM lp){
    if(msg==taskbar){refresh(true);return 0;}
    switch(msg){
    case WM_TIMER: refresh(!icon.szTip[0]); return 0;
    case trayMsg:
        if(lp==WM_RBUTTONUP || lp==WM_LBUTTONUP){
            HMENU menu=CreatePopupMenu();
            AppendMenuW(menu,MF_GRAYED,0,icon.szTip);
            AppendMenuW(menu,MF_STRING,1,paused?L"Resume":L"Pause and restore");
            AppendMenuW(menu,MF_STRING,2,L"Open configuration folder");
            AppendMenuW(menu,MF_STRING,3,L"Exit and restore");
            POINT pt{};GetCursorPos(&pt);SetForegroundWindow(w);
            auto cmd=TrackPopupMenu(menu,TPM_RETURNCMD|TPM_RIGHTBUTTON,pt.x,pt.y,0,w,nullptr);
            DestroyMenu(menu);
            if(cmd==1){paused=!paused;refresh();}
            if(cmd==2) ShellExecuteW(w,L"open",dir.c_str(),nullptr,nullptr,SW_SHOWNORMAL);
            if(cmd==3) SendMessageW(w,WM_CLOSE,0,0);
        }
        return 0;
    case WM_QUERYENDSESSION: return TRUE;
    case WM_ENDSESSION: if(wp) policy.restore();return 0;
    case WM_CLOSE:
        paused=true;refresh();
        if(!policy.count()) DestroyWindow(w);
        return 0;
    case WM_DESTROY:
        KillTimer(w,1);policy.restore();Shell_NotifyIconW(NIM_DELETE,&icon);PostQuitMessage(0);return 0;
    default:return DefWindowProcW(w,msg,wp,lp);
    }
}
int WINAPI wWinMain(HINSTANCE instance,HINSTANCE,LPWSTR,int){
    Handle singleton(CreateMutexW(nullptr,FALSE,L"Local\\MehdiWorkstationController_v1"));
    if(!singleton || GetLastError()==ERROR_ALREADY_EXISTS) return 1;
    WNDCLASSW wc{};wc.lpfnWndProc=window;wc.hInstance=instance;wc.lpszClassName=L"WorkstationController";
    if(!RegisterClassW(&wc)) return 2;
    HWND w=CreateWindowW(wc.lpszClassName,L"Workstation Controller",0,0,0,0,0,nullptr,nullptr,instance,nullptr);
    if(!w) return 3;
    icon.cbSize=sizeof(icon);icon.hWnd=w;icon.uID=1;icon.uCallbackMessage=trayMsg;
    icon.uFlags=NIF_ICON|NIF_MESSAGE|NIF_TIP;
    if(!SetTimer(w,1,1500,nullptr)) return 4;
    refresh(true);
    MSG msg{};
    while(GetMessageW(&msg,nullptr,0,0)>0){TranslateMessage(&msg);DispatchMessageW(&msg);}
    return 0;
}
#else
#include <cassert>
int wmain(int argc,wchar_t**){
    if(argc>1){Sleep(15000);return 0;}
    Paths games=readPaths(L"games.txt"),workers=readPaths(L"workers.txt");
    assert(!games.empty() && !workers.empty());
    for(auto& p:games) assert(GetFileAttributesW(p.c_str())!=INVALID_FILE_ATTRIBUTES);
    for(auto& p:workers) assert(GetFileAttributesW(p.c_str())!=INVALID_FILE_ATTRIBUTES);
    assert(shouldYield({L"D:\\Game.exe"},L"d:\\game.exe",false));
    assert(!shouldYield({L"D:\\Game.exe"},L"c:\\game.exe",false));
    assert(!shouldYield(games,games[0],true) && !shouldYield(games,L"",false));
    puts("PASS configuration, exact path, pause, unknown foreground");
    STARTUPINFOW si{};si.cb=sizeof(si);PROCESS_INFORMATION pi{};
    wstring command=L"\""+self+L"\" child";
    assert(CreateProcessW(self.c_str(),command.data(),nullptr,nullptr,FALSE,
        NORMAL_PRIORITY_CLASS|CREATE_SUSPENDED,nullptr,nullptr,&si,&pi));
    Handle process(pi.hProcess),thread(pi.hThread);
    ResumeThread(thread.h);
    Sleep(200);
    Policy test({self});
    auto scan=[&]{test.scan(games[0],pi.dwProcessId);};
    test.scan(self,pi.dwProcessId);
    assert(!test.count());
    scan();
    assert(test.count() && GetThreadPriority(thread.h)==THREAD_PRIORITY_BELOW_NORMAL);
    assert(GetPriorityClass(process.h)==NORMAL_PRIORITY_CLASS);
    test.restore();
    assert(!test.count() && GetThreadPriority(thread.h)==THREAD_PRIORITY_NORMAL);
    puts("PASS real child thread lowering, untouched process class, restoration");
    SetThreadPriority(thread.h,THREAD_PRIORITY_ABOVE_NORMAL);
    scan();
    assert(GetThreadPriority(thread.h)==THREAD_PRIORITY_ABOVE_NORMAL);
    SetThreadPriority(thread.h,THREAD_PRIORITY_NORMAL);
    scan();
    SetThreadPriority(thread.h,THREAD_PRIORITY_ABOVE_NORMAL);
    test.restore();
    assert(GetThreadPriority(thread.h)==THREAD_PRIORITY_ABOVE_NORMAL);
    puts("PASS custom priorities and external overrides preserved");
    SetThreadPriority(thread.h,THREAD_PRIORITY_NORMAL);
    scan();
    TerminateProcess(process.h,0);
    assert(WaitForSingleObject(process.h,5000)==WAIT_OBJECT_0);
    scan();
    assert(!test.count());
    puts("PASS worker exit");
    return 0;
}
#endif
