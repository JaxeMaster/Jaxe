/* vulkan-1.dll stand-in: hands every call to the RADV DLL beside it. The real loader ignores
 * VK_DRIVER_FILES in elevated processes; nothing outside this folder is changed. */
#include <windows.h>
typedef void (*FN)(void); typedef FN (__stdcall *GIPA)(void*,const char*);
static GIPA real; static INIT_ONCE once=INIT_ONCE_STATIC_INIT; static HMODULE self;
static BOOL CALLBACK init(PINIT_ONCE o,PVOID p,PVOID*c){ wchar_t f[1024]; DWORD n=GetModuleFileNameW(self,f,1000); while(n&&f[n-1]!=L'\\')n--; lstrcpyW(f+n,L"vulkan_radeon.dll");
 HMODULE h=LoadLibraryExW(f,0,LOAD_WITH_ALTERED_SEARCH_PATH); lstrcpyW(f+n,L"amdxc64.dll"); LoadLibraryW(f); if(h) real=(GIPA)GetProcAddress(h,"vk_icdGetInstanceProcAddr"); return 1; }
__declspec(dllexport) FN __stdcall vkGetInstanceProcAddr(void*i,const char*n){ InitOnceExecuteOnce(&once,init,0,0); return real?real(i,n):0; }
BOOL WINAPI DllMain(HINSTANCE h,DWORD r,LPVOID x){ if(r==DLL_PROCESS_ATTACH){self=h;DisableThreadLibraryCalls(h);} return 1; }
