#pragma once
#include <cstdint>
#include <cstring>
#include <cstddef>

// Windows x64 public VISE 1.10 ABI, only the prefixes used by this plugin.
// See https://github.com/letilav0/VISE/blob/v1.2.6/sdk/include/vise.h
namespace vise {
struct Text { const char* data; size_t length; };
inline Text text(const char* s) { return {s,strlen(s)}; }
struct Token { uint32_t id,generation; };
struct Call {
    uint32_t size,argc,retc,flags;
    uint64_t args[32],out[4];
};
struct Info { uint32_t size; uint16_t major,minor; Text name,version,author; };
struct Canvas {
    uint32_t size;
    void* ctx;
    float width,height;
    void* primitives[10];
    uint32_t (*create)(void*,unsigned,unsigned);
    int (*update)(void*,unsigned,const uint8_t*,size_t,unsigned);
    int (*draw)(void*,unsigned,float,float,float,float,float,float,float,float);
    void (*destroy)(void*,unsigned);
};
using Tick=void(*)(void*,double);
using Hud=void(*)(void*,const Canvas*);
using Key=void(*)(void*,unsigned,int,unsigned);
using Remove=int(*)(void*,Token);
struct Host {
    uint32_t size;
    uint16_t major,minor;
    void* ctx;
    void (*log)(void*,int,Text);
    int (*tick)(void*,Tick,void*,Token*);
    Remove untick;
    void* ui[3];
    int (*invoke)(void*,uint64_t,Call*);
    void* interface_call;
    int (*resolve)(void*,Text,uint64_t*);
    int (*menu)(void*,int*);
    void* image;
    void* events[3];
    void* fibers[3];
    int (*hud)(void*,Hud,void*,Token*);
    Remove unhud;
    int (*key)(void*,Key,void*,Token*);
    Remove unkey;
};
static_assert(sizeof(Call)==304 && offsetof(Host,hud)==152 && offsetof(Canvas,create)==104);
}
