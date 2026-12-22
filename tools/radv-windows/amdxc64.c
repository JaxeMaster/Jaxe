/* amdxc64.dll stand-in for RADV on Windows: hands FSR 4 requests to the FSR library the installed
 * AMD driver ships (amdxcffx64.dll). Nothing outside this folder is changed. */
#include <windows.h>
typedef HRESULT (WINAPI *UPD)(void*,unsigned);
static UPD real; static INIT_ONCE once=INIT_ONCE_STATIC_INIT;
static const GUID ffx={0xb58d6601,0x7401,0x4234,{0x81,0x80,0x6f,0xeb,0xfc,0x0e,0x48,0x4c}},
 unk={0,0,0,{0xc0,0,0,0,0,0,0,0x46}}, lag={0x44085fbe,0xe839,0x40c5,{0xbf,0x38,0x0e,0xbc,0x5a,0xb4,0xd0,0xa6}};
static BOOL CALLBACK init(PINIT_ONCE o,PVOID p,PVOID*c){ wchar_t f[1024];
 HMODULE h=GetEnvironmentVariableW(L"RADV_FSR4_DLL",f,1024)?LoadLibraryExW(f,0,LOAD_WITH_ALTERED_SEARCH_PATH):0;
 if(h) real=(UPD)GetProcAddress(h,"UpdateFfxApiProvider"); return 1; }
static HRESULT WINAPI qi(IUnknown*t,REFIID i,void**o){ if(IsEqualGUID(i,&ffx)||IsEqualGUID(i,&unk)){*o=t;return S_OK;} *o=0; return E_NOINTERFACE; }
static ULONG WINAPI ref(IUnknown*t){ return 1; } /* one static object */
static HRESULT WINAPI upd(IUnknown*t,void*d,unsigned n){ InitOnceExecuteOnce(&once,init,0,0); return real?real(d,n):E_NOINTERFACE; }
static void *vt[]={qi,ref,ref,upd}; static struct{void**v;} obj={vt};
__declspec(dllexport) HRESULT __cdecl AmdExtD3DCreateInterface(IUnknown*outer,REFIID i,void**o){
 if(IsEqualGUID(i,&ffx)){*o=&obj;return S_OK;}
 if(IsEqualGUID(i,&lag)&&outer) return outer->lpVtbl->QueryInterface(outer,i,o);
 *o=0; return E_NOINTERFACE; }
__declspec(dllexport) HMODULE WINAPI AmdGetDxcModuleHandle(void){ return GetModuleHandleA(0); }
