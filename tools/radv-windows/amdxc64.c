/* amdxc64.dll stand-in for RADV on Windows: hands FSR 4 requests to the FSR library the installed
 * AMD driver ships (amdxcffx64.dll), and answers its WMMA/intrinsics capability query via
 * vkd3d-proton's ID3D12DeviceExt3::SupportsAGSExtension(WMMA_FP8). Nothing outside this folder is changed. */
#include <windows.h>
typedef HRESULT (WINAPI *UPD)(void*,unsigned);
typedef struct { UINT64 m,n,k; UINT32 a,b,c,d; BYTE sat; BYTE pad[7]; } WmmaOp;
_Static_assert(sizeof(WmmaOp)==48,"48-byte WMMA op");
static UPD real; static INIT_ONCE once=INIT_ONCE_STATIC_INIT;
static const GUID ffx={0xb58d6601,0x7401,0x4234,{0x81,0x80,0x6f,0xeb,0xfc,0x0e,0x48,0x4c}},
 unk={0,0,0,{0xc0,0,0,0,0,0,0,0x46}},
 lag={0x44085fbe,0xe839,0x40c5,{0xbf,0x38,0x0e,0xbc,0x5a,0xb4,0xd0,0xa6}},
 fac_iid={0x014937ec,0x9288,0x446f,{0xa9,0xac,0xd7,0x5a,0x8e,0x3a,0x98,0x4f}},
 wmma_iid={0xf714e11a,0xb54e,0x4e0f,{0xab,0xc5,0xdf,0x58,0xb1,0x81,0x33,0xd1}},
 intr_iid={0xba019d53,0xccab,0x4cbd,{0xb5,0x6a,0x72,0x30,0xed,0x43,0x30,0xad}},
 ext3_iid={0x3aefa75c,0xc9f3,0x4b7f,{0xa1,0x80,0x5d,0xf6,0x95,0xd0,0x83,0xbf}};
static int supports_wmma_fp8(IUnknown*outer){
 if(!outer) return 0;
 void*p=0;
 if(FAILED(outer->lpVtbl->QueryInterface(outer,&ext3_iid,&p))||!p) return 0;
 void**vt=*(void***)p;
 BOOL ok=((BOOL (WINAPI*)(void*,UINT))vt[16])(p,100); /* D3D12_AGS_EXTENSION_WMMA_FP8 */
 ((ULONG (WINAPI*)(void*))vt[2])(p);
 return ok!=0;
}
static BOOL CALLBACK init(PINIT_ONCE o,PVOID p,PVOID*c){ wchar_t f[1024];
 HMODULE h=GetEnvironmentVariableW(L"RADV_FSR4_DLL",f,1024)?LoadLibraryExW(f,0,LOAD_WITH_ALTERED_SEARCH_PATH):0;
 if(h) real=(UPD)GetProcAddress(h,"UpdateFfxApiProvider"); return 1; }
static ULONG WINAPI ref(IUnknown*t){ return 1; } /* static singletons */
static HRESULT WINAPI unimpl(IUnknown*t){ return E_NOTIMPL; }
static HRESULT WINAPI qi_ffx(IUnknown*t,REFIID i,void**o){ if(IsEqualGUID(i,&ffx)||IsEqualGUID(i,&unk)){*o=t;return S_OK;} *o=0; return E_NOINTERFACE; }
static HRESULT WINAPI upd(IUnknown*t,void*d,unsigned n){ InitOnceExecuteOnce(&once,init,0,0); return real?real(d,n):E_NOINTERFACE; }
static void *vt[]={qi_ffx,ref,ref,upd}; static struct{void**v;} obj={vt};
static HRESULT WINAPI qi_wmma(IUnknown*t,REFIID i,void**o){ if(IsEqualGUID(i,&wmma_iid)||IsEqualGUID(i,&unk)){*o=t;return S_OK;} *o=0; return E_NOINTERFACE; }
static HRESULT WINAPI get_wmma_ops(IUnknown*t,UINT64*count,WmmaOp*ops){
 if(!count) return E_INVALIDARG;
 if(!ops){ *count=1; return S_OK; }
 if(*count==0) return S_OK;
 ops[0]=(WmmaOp){16,16,16,0xb,0xb,1,1,0,{0}};
 *count=1;
 return S_OK;
}
static void *wmma_vt[]={qi_wmma,ref,ref,unimpl,unimpl,unimpl,unimpl,unimpl,unimpl,unimpl,unimpl,unimpl,unimpl,unimpl,unimpl,unimpl,get_wmma_ops};
static struct{void**v;} wmma_obj={wmma_vt};
static HRESULT WINAPI qi_intr(IUnknown*t,REFIID i,void**o){ if(IsEqualGUID(i,&intr_iid)||IsEqualGUID(i,&unk)){*o=t;return S_OK;} *o=0; return E_NOINTERFACE; }
static HRESULT WINAPI intr_check(IUnknown*t,UINT32 op){ return (op==0x1f||op==0x20)?S_OK:E_NOTIMPL; }
static HRESULT WINAPI intr_enable(IUnknown*t){ return S_OK; }
static void *intr_vt[]={qi_intr,ref,ref,unimpl,intr_check,intr_enable};
static struct{void**v;} intr_obj={intr_vt};
static HRESULT WINAPI qi_fac(IUnknown*t,REFIID i,void**o){ if(IsEqualGUID(i,&fac_iid)||IsEqualGUID(i,&unk)){*o=t;return S_OK;} *o=0; return E_NOINTERFACE; }
static HRESULT WINAPI fac_create(IUnknown*t,IUnknown*outer,REFIID i,void**o){
 if(!o) return E_POINTER;
 *o=0;
 if(IsEqualGUID(i,&wmma_iid)&&supports_wmma_fp8(outer)){ *o=&wmma_obj; return S_OK; }
 if(IsEqualGUID(i,&intr_iid)&&supports_wmma_fp8(outer)){ *o=&intr_obj; return S_OK; }
 return E_NOINTERFACE;
}
static void *fac_vt[]={qi_fac,ref,ref,fac_create};
static struct{void**v;} fac_obj={fac_vt};
__declspec(dllexport) HRESULT __cdecl AmdExtD3DCreateInterface(IUnknown*outer,REFIID i,void**o){
 if(!o) return E_POINTER;
 *o=0;
 if(IsEqualGUID(i,&ffx)){*o=&obj;return S_OK;}
 if(IsEqualGUID(i,&lag)&&outer) return outer->lpVtbl->QueryInterface(outer,i,o);
 if(IsEqualGUID(i,&fac_iid)&&supports_wmma_fp8(outer)){*o=&fac_obj;return S_OK;}
 return E_NOINTERFACE; }
__declspec(dllexport) HMODULE WINAPI AmdGetDxcModuleHandle(void){ return GetModuleHandleA(0); }
