// Functional host for the real plugin DLL. No game files or proprietary data.
#define NOMINMAX
#include <windows.h>
#include <cassert>
#include <cstdio>
#include <fstream>
#include <string>
#include <map>
#include "projection.h"
#include "vise_api.h"
using namespace vise;
using namespace lucia;

struct Fixture {
    Pose pose{};
    Hands hands{};
#ifdef SCENE_TEST
    Vec upper{},lower{},rotation{};
    Vec travel{},simulationLead{};
    unsigned drawnPositions=0;
    bool paused=false,phone=false,noDepth=false,dropPose=false;
    unsigned hp=100;
    static unsigned keyOf(const char* label) {
        unsigned h=0;
        for(;*label;label++) {h+=(unsigned char)*label; h+=h<<10; h^=h>>6;}
        h+=h<<3; h^=h>>11; return h+(h<<15);
    }
#endif
    Vec eye{0,-2.8f,0},angles{};
    float degrees=51;
    bool airborne=false,occluded=false;
    unsigned first=0,tiles=0,available=4;
    bool stall=false;
    bool onPlayer=true,cutscene=false,riding=false,missing=false,fail=false;
    bool partner=false,persistent=false,switching=false,wrongPartner=false;
    unsigned jasonWrites=0,partnerQueries=0;
    unsigned alpha=255, drawn=0, next=0;
    void* user=nullptr;
    Tick tick=nullptr;
    Key key=nullptr;
    Hud hud=nullptr;
    std::map<uint64_t,std::string> calls;
    std::vector<uint8_t> pixels;
    int invoke(uint64_t hash,Call& c) {
        auto n=calls.at(hash);
        auto a=c.args;
        c.retc=1;
#ifdef SCENE_TEST
        if(n=="MISC::_GET_PAUSE_STATE_FLAGS") {c.out[0]=paused;return 0;}
        if(n=="MOBILE::_IS_PED_MOBILE_PHONE_ACTIVE") {c.out[0]=phone;return 0;}
        if(n=="ENTITY::GET_ENTITY_HEALTH") {c.out[0]=hp;return 0;}
        if(n=="PED::GET_PED_LAST_DAMAGE_BONE") {
            assert(a[2] && c.argc==3);
            *reinterpret_cast<unsigned*>(a[2])=1;
            c.out[0]=1;return 0;
        }
        if(n=="PED::GET_PED_BONE_INDEX") {c.out[0]=a[2];return 0;}
        if(n=="ENTITY::_GET_LAST_DRAWN_POSITION_OF_ENTITY_BONE") {
            assert(riding && onPlayer && a[0]==11 && a[1]==0x100000002 && c.argc==3 && !a[2]);
            ++drawnPositions;
            if(!travel.length()) return -1;
            Vec p=pose[0]+travel;
            memcpy(c.out,&p,12); c.retc=2;return 0;
        }
        if(n=="ENTITY::_GET_LAST_DRAWN_ROTATION_OF_ENTITY_BONE") {
            assert(c.argc==5 && a[2]==2 && a[4]==2);
            memcpy(c.out,&rotation,12); c.retc=2;return 0;
        }
#endif
        if(n=="PLAYER::_GET_PLAYER_CHARACTER_HASH") {
            assert(c.argc==1 && a[0]==0);
            c.out[0]=onPlayer?0xd058819fu:0x072b3ff4u;
        } else if(n=="PLAYER::_GET_PARTNER_PED") {
            assert(!onPlayer && c.argc==0);
            ++partnerQueries;
            c.out[0]=wrongPartner?33:partner?11:0;
            c.out[1]=c.out[0]?0x100000002:0;
            c.retc=2;
        } else if(n=="PERSCHAR::_IS_PERSISTENT_CHARACTER_ENTITY_READY") {
            assert(a[0]==0xd058819fu);
            c.out[0]=persistent;
        } else if(n=="PERSCHAR::_QUERY_PERSCHAR_INDEX_FROM_HASH") {
            assert(persistent && a[0]==0xd058819fu);
            c.out[0]=44;c.out[1]=55;c.retc=2;
        } else if(n=="PERSCHAR::_GET_PERSCHAR_PED_INDEX") {
            assert(a[0]==44 && a[1]==55);
            c.out[0]=11;c.out[1]=0x100000002;c.retc=2;
        } else if(n=="STREAMING::IS_PLAYER_SWITCH_IN_PROGRESS") {
            c.out[0]=switching;
        } else if(n=="PLAYER::PLAYER_PED_ID") {
            c.out[0]=onPlayer?11:22;
            c.out[1]=0x100000002;
            c.retc=2;
        } else if(n=="ENTITY::GET_ENTITY_MODEL") {
            c.out[0]=a[0]==11?0x6B13B6B43F959856ull:17;
        } else if(n=="ENTITY::GET_ENTITY_BONE_INDEX_BY_NAME") {
#ifdef SCENE_TEST
            if(a[2]==keyOf("facial_c_lipupper")) {c.out[0]=43;return 0;}
            if(a[2]==keyOf("facial_c_liplower")) {c.out[0]=44;return 0;}
#endif
            if(!first) first=(unsigned)a[2];
            if(first==a[2]) next=0;
            c.out[0]=missing || next>=43 ? ~0ull : next++;
        } else if(n=="ENTITY::GET_WORLD_POSITION_OF_ENTITY_BONE") {
#ifdef SCENE_TEST
            if(dropPose && a[2]==2) return -1;
            if(a[2]==43 || a[2]==44) {
                if(!upper.length()) return -1;
                Vec p=a[2]==43?upper:lower;
                memcpy(c.out,&p,12); c.retc=2; return 0;
            }
#endif
            assert(a[0]==11 && a[1]==0x100000002 && a[2]<43);
            unsigned i=(unsigned)a[2];
            Vec p=i<15 ? pose[i] : hands.side[(i-15)/14][(i-15)%14];
#ifdef SCENE_TEST
            p=p+travel+simulationLead;
#endif
            memcpy(c.out,&p,12); c.retc=2;
        } else if(n=="CAMERA::GET_FINAL_RENDERED_CAM_COORD") {
            Vec camera=eye;
#ifdef SCENE_TEST
            camera=camera+travel;
#endif
            memcpy(c.out,&camera,12); c.retc=2;
        } else if(n=="CAMERA::GET_FINAL_RENDERED_CAM_ROT") {
            assert(c.argc==1 && a[0]==2);
            memcpy(c.out,&angles,12); c.retc=2;
        } else if(n=="CAMERA::GET_FINAL_RENDERED_CAM_FOV") {
            memcpy(c.out,&degrees,4);
        } else if(n=="ENTITY::IS_ENTITY_IN_AIR") c.out[0]=airborne;
        else if(n=="ENTITY::IS_ENTITY_OCCLUDED") c.out[0]=occluded;
        else if(n=="CLOCK::GET_CLOCK_HOURS") c.out[0]=10;
        else if(n=="ENTITY::SET_ENTITY_ALPHA") {
            if(a[0]==22) ++jasonWrites;
            assert(a[0]==11 && a[1]==0x100000002 && c.argc==4);
            assert(a[2]==255 || (drawn>=2 && (onPlayer || partner || persistent) && !cutscene && (!riding || !hud)));
            alpha=(unsigned)a[2];
        } else if(n=="ENTITY::DOES_ENTITY_EXIST") c.out[0]=1;
        else if(n=="ENTITY::GET_ENTITY_ALPHA") c.out[0]=alpha;
        else if(n=="ANIMSCENE::_IS_CUTSCENE_PLAYING") c.out[0]=cutscene;
        else if(n=="PED::IS_PED_IN_ANY_VEHICLE") c.out[0]=riding;
        return 0;
    }
} f;

#ifdef SCENE_TEST
#include "scene_test.h"
#endif

int wmain(int argc,wchar_t** argv) {
    setvbuf(stdout,nullptr,_IONBF,0);
    assert(argc==3);
    auto dll=LoadLibraryExW(argv[1],nullptr,LOAD_LIBRARY_SEARCH_SYSTEM32);
    assert(dll);
    auto init=reinterpret_cast<int(*)(const Host*,Info*)>(GetProcAddress(dll,"vise_plugin_init"));
    auto shutdown=reinterpret_cast<void(*)(const Host*)>(GetProcAddress(dll,"vise_plugin_shutdown"));
    assert(init && shutdown);
    Host h{sizeof(Host),1,10};
    h.log=[](void*,int,Text t){printf("%.*s\n",(int)t.length,t.data);};
    h.tick=[](void*,Tick fn,void* u,Token* t){ f.tick=fn; f.user=u; t->id=1; return 0; };
    h.hud=[](void*,Hud fn,void*,Token* t){ f.hud=fn; t->id=2; return 0; };
    h.key=[](void*,Key fn,void*,Token* t){ f.key=fn; t->id=3; return 0; };
    h.untick=h.unhud=h.unkey=[](void*,Token){ return 0; };
    h.invoke=[](void*,uint64_t id,Call* c){return f.invoke(id,*c);};
    h.resolve=[](void*,Text name,uint64_t* id){
        *id=1+f.calls.size(); f.calls[*id]=std::string(name.data,name.length); return 0;
    };
    Info info{};
    SetEnvironmentVariableW(L"JAXE_LUCIA_RIG",nullptr);
    assert(init(&h,&info)==0 && !f.tick); shutdown(&h);
    SetEnvironmentVariableW(L"JAXE_LAUNCHER_DIR",argv[2]);
    SetEnvironmentVariableW(L"JAXE_LUCIA_RIG",L"1");
    h.minor=9; assert(init(&h,&info)!=0); h.minor=10;
    std::ifstream in((std::wstring(argv[2])+L"\\character-previews\\lucia.jaxerig").c_str(),std::ios::binary);
    char magic[8]; in.read(magic,8); in.read((char*)f.pose.data(),sizeof(Pose));
    if(memcmp(magic,"JAXERIG3",8)==0) {
        in.read((char*)&f.hands.mask,4);
        for(int i=0;i<2;i++) if(f.hands.mask&(1u<<i)) in.read((char*)&f.hands.side[i],sizeof(Fingers));
    }
    assert(in.good());
    Vec root=f.pose[0]; float scale=.62f/(f.pose[2]-root).length();
    auto place=[&](Vec p){ p=(p-root)*scale; return Vec{-p.x,p.z,p.y}; };
    for(auto& p:f.pose) p=place(p);
    for(auto& hand:f.hands.side) for(auto& p:hand) p=place(p);
    Mesh seam{};
    seam.rest=f.pose;
    Vertex v{};
    v.rest.pos=(shoulders(f.pose)+f.pose[2])*.5f;
    v.weights[0]=255; v.joints[0]=1;
    seam.vertices.push_back(v);
    v.joints[0]=2; seam.vertices.push_back(v);
    auto bent=f.pose;
    bent[2]=bent[2]+Vec{.03f,.12f,.05f};
    std::vector<Point> result;
    skin(seam,bent,result);
    assert((result[0].pos-result[1].pos).length()<1.e-6f);
    puts("PASS head and spine remain joined at a split collar seam");
    Face face{};
    face.hasLips=true;
    auto axis=torso(f.pose);
    auto lips=f.pose[2]+axis.z*.114f-axis.y*.025f;
    face.leftLip=lips+axis.x*.023f;
    face.rightLip=lips-axis.x*.023f;
    Transform chest{axis,axis,f.pose[0],f.pose[0],1,1};
    auto head=headFrame(f.pose,f.pose,face,chest);
    auto lip=f.pose[2]+(axis.z*.67f-axis.y*.13f)*(f.pose[2]-shoulders(f.pose)).length();
    assert((head.point(lip)-lips-axis.z*.011f).length()<.0001f);
    face.hasMouth=true;
    face.mouth=f.pose[2]+axis.z*.097f-axis.y*.04f+axis.x*.058f;
    head=headFrame(f.pose,f.pose,face,chest);
    assert((head.point(lip)-face.mouth).length()<.0001f);
    assert((head.target-f.pose[2]).length()<.02f && head.dst.z.dot(axis.x)>.3f);
    face.mouth=f.pose[2]-axis.z*.12f;
    head=headFrame(f.pose,f.pose,face,chest);
    assert((head.target-f.pose[2]).length()<.0001f);
    puts("PASS lip corner and central contact, head turn and malformed landmark");
    float reach=(f.pose[2]-shoulders(f.pose)).length();
    auto crouch=headFrame(f.pose,bent,{},chest);
    assert((crouch.target-shoulders(bent)).length()<=reach+.0001f);
    Face driver{}; driver.seated=true;
    auto seated=headFrame(f.pose,f.pose,driver,chest);
    assert((seated.target-shoulders(f.pose)).length()<reach*.88f);
    Mesh hair{};hair.rest=f.pose;
    v.rest.pos=f.pose[2]+axis.y*(reach*1.6f);
    hair.vertices.push_back(v);
    skin(hair,f.pose,result,{},driver);
    assert((result[0].pos-seated.target).dot(axis.y)<reach*.9f);
    puts("PASS crouch neck limit and seated crown clearance");
    SeatCamera filter;
    for(unsigned i=0;i<30;i++) {
        Vec origin{0,i*.7f,0};
        auto cam=Camera::make(origin+Vec{0,i%2?-4.3f:-3.7f,.7f}-origin,{},51);
        filter.update(cam,true);
        if(i>1) assert(fabsf(cam.pos.y+4)<.001f);
    }
    auto cut=Camera::make({4,0,1},{0,0,1.57f},51);
    filter.update(cut,true); assert(cut.pos.x==4);
    filter.update(cut,false); assert(!filter.count);
    auto travel=Camera::make({0,-4,1},{},51);
    assert(!filter.update(travel,true,{6,0,0},{6,0,0}));
    auto stale=travel;
    stale.pos.x=-.3f;
    assert(!filter.update(stale,true,{6.3f,0,0},{6,0,0}) && stale.pos.x==-.3f);
    auto turned=Camera::make({-.6f,-4,1},{0,0,.4f},51);
    assert(!filter.update(turned,true,{7.3f,0,0},{7,0,0}) && turned.pos.x==-.6f);
    assert(!filter.update(cut,false) && !filter.count && filter.lastDrawn.length()==0);
    puts("PASS camera-relative driving jitter, turn and exit");
#ifdef SCENE_TEST
    assert(init(&h,&info)==0 && f.tick && !f.hud && renderer);
    SceneFixture gpu;
    gpu.run();
    shutdown(&h);
    assert(!renderer);
#else
    assert(init(&h,&info)==0 && f.tick && f.hud && f.key);
    Canvas d{sizeof(Canvas),nullptr,1600,1000};
    d.create=[](void*,unsigned w,unsigned h){
        assert(w==1024 && h==1024 && f.tiles<4);
        return f.tiles<f.available ? ++f.tiles : 0u;
    };
    d.update=[](void*,unsigned,const uint8_t* src,size_t len,unsigned stride){
        assert(len==1024*1024*4 && stride==1024*4);
        if(f.stall) Sleep(180);
        f.pixels.assign(src,src+len); return f.fail?0:1;
    };
    d.draw=[](void*,unsigned,float x,float y,float w,float h,float,float,float,float) {
        assert(x>=0 && y>=0 && w>0 && h>0 && x+w<=1600.1f && y+h<=1000.1f);
        f.drawn++; return 1;
    };
    auto tick=[](){ f.tick(f.user,.016); };
    auto draw=[&](){ f.hud(f.user,&d); };
    auto show=[&](){
        tick();draw();tick();draw();tick();
        if(f.alpha!=0) printf("Activation failed at %u draws, %u canvases, %u joint lookups\n",f.drawn,f.tiles,f.next);
        assert(f.alpha==0);
    };
    f.onPlayer=false; tick();draw();assert(f.alpha==255 && f.drawn==0);
    f.onPlayer=true; f.missing=true; tick();draw();assert(f.alpha==255 && f.drawn==0);
    f.missing=false; f.alpha=92;tick();draw();assert(f.alpha==92 && !f.drawn);
    f.alpha=255; tick(); tick(); assert(f.alpha==255);
    f.stall=true;draw();tick();assert(f.alpha==255 && f.drawn==0);
    f.stall=false;
    show();
    assert(f.drawn==2);
    f.alpha=255;tick();assert(f.alpha==0);
    puts("PASS late first frame, fresh activation and same-player opacity reset");
    auto shadow=[](){
        unsigned count=0;
        for(size_t i=0;i<f.pixels.size();i+=4)
            if(!f.pixels[i] && !f.pixels[i+1] && !f.pixels[i+2] &&
               f.pixels[i+3]>=90 && f.pixels[i+3]<120) count++;
        return count;
    };
    auto grounded=shadow();
    assert(grounded>80);
    f.airborne=true;
    for(auto& q:f.pose) q.z+=.28f;
    tick();draw();assert(shadow()>80);
    for(auto& q:f.pose) q.z-=.28f;
    printf("PASS %u grounded shadow pixels, shadow retained in air\n",grounded);
    f.airborne=false;tick();draw();
    auto eye=f.eye;
    unsigned draws=f.drawn;
    f.eye={0,-.7f,.53f}; tick();draw();tick();
    assert(f.alpha==0 && f.drawn>draws);
    f.eye={0,-.9f,-.48f}; tick();draw();tick();
    assert(f.alpha==0);
    f.eye=eye;
    f.occluded=true;tick();draw();assert(f.alpha==0);
    f.occluded=false;tick();draw();assert(f.alpha==0);
    puts("PASS cropped pelvis, cropped head and brief occlusion");
    if(f.hands.mask==3) {
        auto idle=f.pixels;
        auto& finger=f.hands.side[1][3];
        auto original=finger; finger=finger+Vec{.012f,.008f,.009f};
        tick();draw();assert(f.pixels!=idle && f.alpha==0);
        finger={};tick();draw();assert(f.alpha==0);
        finger=original;tick();draw();assert(f.pixels==idle);
        puts("PASS independent right index finger, lost hand and recovery");
    }
    auto before=f.pixels;
    f.pose[5]=f.pose[4]+Vec{-.18f,.18f,-.08f};
    tick();draw(); assert(f.pixels!=before && f.alpha==0);
    size_t changed=0;
    for(size_t i=0;i<before.size();i+=4) if(memcmp(&before[i],&f.pixels[i],4)) changed++;
    assert(changed>200);
    printf("PASS moving wrist changed %zu pixels\n",changed);
    f.fail=true;draw();tick();assert(f.alpha==255);
    f.fail=false;show();f.cutscene=true;tick();assert(f.alpha==255);
    f.cutscene=false;show();f.riding=true;tick();assert(f.alpha==255);
    f.riding=false;show();f.onPlayer=false;tick();assert(f.alpha==255);
    f.onPlayer=true;show();f.key(f.user,VK_F8,1,2);tick();assert(f.alpha==255);
    f.key(f.user,VK_F8,1,2);show();Sleep(180);tick();assert(f.alpha==255);
    auto wide=d;
    wide.width=2560; wide.height=1440;
    wide.draw=[](void*,unsigned,float x,float y,float w,float h,float,float,float,float){
        assert(x>=0 && y>=0 && x+w<2561 && y+h<1441);
        ++f.drawn; return 1;
    };
    f.eye={0,-.52f,.54f};
    auto zoom=[&](){
        tick();f.hud(f.user,&wide);tick();f.hud(f.user,&wide);tick();
        assert(f.alpha==0);
    };
    zoom();assert(f.tiles==4);
    f.cutscene=true;tick();assert(f.alpha==255);shutdown(&h);
    f.cutscene=false; f.available=1; f.tiles=0;
    assert(init(&h,&info)==0);
    zoom();assert(f.tiles==1);
    f.cutscene=true;tick();assert(f.alpha==255);
    puts("PASS large close-up with four canvases and with only one available");
    shutdown(&h);
    puts("PASS opt-out, ABI, player selection, partial pose, alpha, canvas, scene, vehicle, switch, shortcut and timeout");
#endif
}
