// Single-player visual experiment. Only the VISE script tick calls game natives.
// The render callback sees an immutable pose snapshot, never a game pointer.
#include "studio.h"
#include "projection.h"
#include "scene.h"
#include "vise_api.h"
#include <atomic>
#include <bit>
#include <fstream>
#include <mutex>
#include <string>

namespace lucia {
using namespace vise;
using Cell=uint64_t;
struct Ped {
    Cell lo,hi;
    bool operator==(const Ped&) const = default;
    explicit operator bool() const { return lo || hi; }
};
constexpr Cell luciaModel=0x6B13B6B43F959856ull;
constexpr const char* names[]={
    "PLAYER::PLAYER_PED_ID","ENTITY::GET_ENTITY_MODEL","ENTITY::GET_ENTITY_BONE_INDEX_BY_NAME",
    "ENTITY::GET_WORLD_POSITION_OF_ENTITY_BONE","CAMERA::GET_FINAL_RENDERED_CAM_COORD",
    "CAMERA::GET_FINAL_RENDERED_CAM_ROT","CAMERA::GET_FINAL_RENDERED_CAM_FOV",
    "ENTITY::GET_ENTITY_ALPHA","ENTITY::SET_ENTITY_ALPHA","ANIMSCENE::_IS_CUTSCENE_PLAYING",
    "STREAMING::IS_PLAYER_SWITCH_IN_PROGRESS","CAMERA::IS_SCREEN_FADED_OUT",
    "PED::IS_PED_IN_ANY_VEHICLE","ENTITY::IS_ENTITY_OCCLUDED","ENTITY::DOES_ENTITY_EXIST",
    "ENTITY::IS_ENTITY_IN_AIR","INTERIOR::GET_INTERIOR_FROM_ENTITY","CLOCK::GET_CLOCK_HOURS","CLOCK::GET_CLOCK_MINUTES",
    "ENTITY::_GET_LAST_DRAWN_ROTATION_OF_ENTITY_BONE","MOBILE::_IS_PED_MOBILE_PHONE_ACTIVE",
    "MISC::_GET_PAUSE_STATE_FLAGS","ENTITY::GET_ENTITY_HEALTH","PED::GET_PED_LAST_DAMAGE_BONE",
    "PED::GET_PED_BONE_INDEX","PED::_IS_BLOODY",
    "PLAYER::_GET_PLAYER_CHARACTER_HASH","PLAYER::_GET_PARTNER_PED",
    "PERSCHAR::_IS_PERSISTENT_CHARACTER_ENTITY_READY","PERSCHAR::_QUERY_PERSCHAR_INDEX_FROM_HASH",
    "PERSCHAR::_GET_PERSCHAR_PED_INDEX","ENTITY::_GET_LAST_DRAWN_POSITION_OF_ENTITY_BONE"
};
enum Native { Player,Model,Bone,World,CamPos,CamRot,Fov,Alpha,SetAlpha,Scene,Switch,Fade,Riding,Occluded,Exists,
              Air,Inside,Hours,Minutes,Rotation,Phone,Paused,Health,DamageBone,PedBone,Bloody,
              Protagonist,Partner,Ready,Character,CharacterPed,DrawnPosition };
constexpr const char* joints[]={
    "skel_pelvis","skel_spine0","skel_head","skel_l_upperarm","skel_l_forearm","skel_l_hand",
    "skel_r_upperarm","skel_r_forearm","skel_r_hand","skel_l_thigh","skel_l_calf","skel_l_foot",
    "skel_r_thigh","skel_r_calf","skel_r_foot"
};
inline unsigned nameKey(const char* s) {
    unsigned v=0;
    for(;*s;s++) { v+=(unsigned char)*s; v+=v<<10; v^=v>>6; }
    v+=v<<3; v^=v>>11; return v+(v<<15);
}
struct Snapshot {
    Pose pose;
    Hands hands;
    Face face;
    Effects effects;
    Camera camera;
    Shadow shadow;
    float pelvisZ;
    bool airborne;
    ULONGLONG time;
    unsigned epoch;
};
struct Runtime {
    const Host* api;
    Token tick{},hud{},key{};
    Cell hashes[std::size(names)]{};
    std::unique_ptr<Studio> studio;
    std::unique_ptr<ScenePass> pass;
    Bind bind=nullptr;
    bool connected=false;
    unsigned neck=~0u,lipL=~0u,lipR=~0u;
    unsigned upper=~0u,lower=~0u;
    bool reportedFace=false;
    bool calibrated=false;
    Frame reference{};
    SeatCamera seat{};
    bool reportedSeat=false;
    Effects effects{};
    unsigned health=0,hitCount=0;
    std::atomic<ULONGLONG> escape{0};
    ULONGLONG lastFresh=0;
    bool paused=false;
    unsigned groundEpoch=0;
    float worldFloor=0;
    const Mesh& mesh() const {return pass ? pass->mesh : studio->mesh;}
    std::mutex guard;
    Snapshot pending{};
    ULONGLONG lastShown=0;
    unsigned shown=0,epoch=1;
    std::atomic<bool> toggle=false;
    bool enabled=true;
    Ped tracking{},hidden{};
    unsigned indices[15]{};
    unsigned digitIndices[2][14]{},trackedHands=0;
    unsigned canvas[4]{},capacity=4;
    static constexpr unsigned side=1024;
    std::vector<uint8_t> pixels;
    std::vector<uint8_t> tile;
    explicit Runtime(const Host* host):api(host),tile(side*side*4) {}
    void log(const char* message) { api->log(api->ctx,2,text(message)); }
    Call invoke(Native name,std::initializer_list<Cell> args={},unsigned required=1) {
        Call c={sizeof(Call),(unsigned)args.size()};
        require(hashes[name]!=0);
        std::copy(args.begin(),args.end(),c.args);
        require(api->invoke(api->ctx,hashes[name],&c)==0 && c.retc>=required);
        return c;
    }
    bool flag(Native n,std::initializer_list<Cell> args={}) {return (uint32_t)invoke(n,args).out[0]!=0;}
    void opacity(Ped id,unsigned value) {invoke(SetAlpha,{id.lo,id.hi,value,0},0);}
    void restore() {
        if(!hidden) return;
        try {
            auto [l,h]=hidden;
            if(flag(Exists,{l,h}) && invoke(Model,{l,h}).out[0]==luciaModel &&
               (unsigned)invoke(Alpha,{l,h}).out[0]==0) {
                opacity(hidden,255);
                if((unsigned)invoke(Alpha,{l,h}).out[0]==0) return;
            }
            hidden={};
            log("Lucia | released original model");
        } catch(...) { /* Retry on the next script tick while the handle remains ours. */ }
    }
    void suspend() {
        {
            std::lock_guard lock(guard);
            pending.time=lastShown=shown=0;
            paused=false;
            ++epoch;
        }
        tracking={};
        escape=0;
        calibrated=false;
        seat={};
        health=hitCount=0;
        effects={};
        restore();
    }
    Vec vector(Native n,std::initializer_list<Cell> args={}) {
        Call c=invoke(n,args,2);
        Vec p;
        memcpy(&p,c.out,sizeof(p));
        require(p.length()<1.e6f);
        return p;
    }
    bool recent() {
        std::lock_guard lock(guard);
        auto now=GetTickCount64();
        return hidden && shown && now<=pending.time+90 && now<=lastShown+90;
    }
    void resolveHands(Ped id) {
        trackedHands=0;
        constexpr int digit[]={1,2,11,12,13,21,22,23,31,32,33,41,42,43};
        for(int j=0;j<2;j++) if(mesh().hands.mask&(1u<<j)) {
            try {
                char label[]="skel_l_finger00";
                if(j) label[5]='r';
                for(int k=0;k<14;k++) {
                    label[13]=char('0'+digit[k]/10);
                    label[14]=char('0'+digit[k]%10);
                    auto index=(unsigned)invoke(Bone,{id.lo,id.hi,nameKey(label)}).out[0];
                    require(index<2048);
                    digitIndices[j][k]=index;
                }
                trackedHands|=1u<<j;
            } catch(...) { /* Some player rigs only have wrists. */ }
        }
    }
    void resolveFace(Ped id) {
        auto index=[&](const char* label) {
            try {return (unsigned)invoke(Bone,{id.lo,id.hi,nameKey(label)}).out[0];}
            catch(...) {return ~0u;}
        };
        neck=index("skel_neck0");
        upper=lower=~0u;
        constexpr const char* centres[][2]={
            {"fb_upperlip_000","fb_lowerlip_000"},
            {"fb_upperliproot_000","fb_lowerliproot_000"},
            {"facial_c_lipupper","facial_c_liplower"},
            {"facial_c_lip_upper","facial_c_lip_lower"},
            {"facial_c_upperlip","facial_c_lowerlip"}
        };
        for(auto& pair:centres) {
            unsigned a=index(pair[0]),b=index(pair[1]);
            if(a!=b && a<2048 && b<2048) {upper=a; lower=b; break;}
        }
        lipL=lipR=~0u;
        constexpr const char* pairs[][2]={
            {"fb_l_lip_corner_000","fb_r_lip_corner_000"},
            {"facial_l_lipcorner","facial_r_lipcorner"},
            {"facial_l_lip_corner","facial_r_lip_corner"},
            {"facial_l_mouthcorner","facial_r_mouthcorner"},
            {"facial_l_lipupper","facial_r_lipupper"}
        };
        for(auto& pair:pairs) {
            unsigned a=index(pair[0]),b=index(pair[1]);
            if(a!=b && a<2048 && b<2048) {lipL=a; lipR=b; break;}
        }
    }
    void sampleFace(Snapshot& s,Ped id,Vec origin) {
        auto point=[&](unsigned idx) {return vector(World,{id.lo,id.hi,idx})-origin;};
        // A position alone cannot reproduce nodding or turning around the
        // neck. Calibrate the local axes once, since head bind axes differ.
        if(hashes[Rotation]) try {
            Vec r=vector(Rotation,{id.lo,id.hi,indices[2],1,2});
            float peak=std::max({fabsf(r.x),fabsf(r.y),fabsf(r.z)});
            require(peak>1e-5f && peak<=360.f);
            if(peak>6.284f) r=r*.01745329252f;
            auto c=Camera::make({},r,60);
            Frame axes{c.right,c.forward,c.up},body=torso(s.pose);
            if(!calibrated) {
                reference={axes.local(body.x),axes.local(body.y),axes.local(body.z)};
                calibrated=true;
                log("Lucia | head rotation available");
            }
            Frame head{axes.world(reference.x),axes.world(reference.y),axes.world(reference.z)};
            if(head.y.dot(body.y)>.15f && head.z.dot(body.z)>-.2f) {
                s.face.rotation=head;
                s.face.rotated=true;
            }
        } catch(...) {}
        if(neck<2048) try {
            s.face.neck=point(neck);
            float span=(s.pose[2]-s.face.neck).length();
            s.face.hasNeck=span>.05f && span<.22f;
        } catch(...) {}
        if(upper<2048 && lower<2048) try {
            Vec a=point(upper),b=point(lower);
            Vec centre=(a+b)*.5f;
            float span=(centre-s.pose[2]).length();
            if((a-b).length()<.065f && span>.035f && span<.19f) {
                s.face.mouth=centre; s.face.hasMouth=true;
            }
        } catch(...) {}
        if(lipL<2048 && lipR<2048) try {
            Vec a=point(lipL),b=point(lipR);
            float width=(a-b).length();
            Vec v=(a+b)*.5f-s.pose[2];
            if(width>.012f && width<.09f && v.length()<.19f && v.length()>.035f) {
                s.face.leftLip=a; s.face.rightLip=b; s.face.hasLips=true;
            }
        } catch(...) {}
    }
    void sampleDamage(Ped id) {
        if(!pass || !hashes[Health]) return;
        unsigned value=(unsigned)invoke(Health,{id.lo,id.hi}).out[0];
        unsigned before=health;
        health=value;
        if(hitCount && value>before && !flag(Bloody,{id.lo,id.hi})) {
            effects={}; hitCount=0;
        }
        if(!before || value>=before || !value || before>100000) return;
        alignas(16) Cell bone[4]={~0ull};
        if(!flag(DamageBone,{id.lo,id.hi,reinterpret_cast<Cell>(bone)})) return;
        unsigned tag=(unsigned)bone[0];
        if(tag==~0u) return;
        auto& m=mesh();
        unsigned index=~0u;
        if(hashes[PedBone]) index=(unsigned)invoke(PedBone,{id.lo,id.hi,tag}).out[0];
        unsigned joint=15;
        for(unsigned j=0;j<15;j++) if(indices[j]==index || indices[j]==tag) {joint=j;break;}
        if(joint==15 && !flag(Bloody,{id.lo,id.hi})) return;
        auto body=torso(m.rest);
        float unit=legLength(m.rest)/1.57f;
        // Bone reports identify an area, not the exact bullet entry point.
        // Anchor an approximate mark on the nearest imported surface there.
        float lateral=(hitCount%2 ? -.046f:.046f)*unit;
        Vec goal=m.rest[0]+(shoulders(m.rest)-m.rest[0])*(.8f-.14f*(hitCount%3))
                +body.x*lateral+body.z*(.14f*unit);
        if(joint==2) goal=m.rest[2]+body.z*(.104f*unit)+body.x*(lateral*.5f);
        else if(joint<15 && joint>=3) goal=m.rest[joint]+body.z*(.04f*unit);
        else if(joint==0) goal=m.rest[0]+body.z*(.12f*unit)+body.x*lateral;
        float best=unit*.24f;
        Row anchor{};
        for(auto& p:m.parts) if(p.surface[3]!=3) for(unsigned i=0;i<p.count;i++) {
            auto pos=m.vertices[m.indices[p.first+i]].rest.pos;
            float d=(pos-goal).length();
            if(d<best) {best=d;anchor={pos,unit*(joint==2?.021f:.036f)};}
        }
        if(anchor.offset>0) {
            effects.hits[hitCount++%4]=anchor;
            if(hitCount==1) log("Lucia | damage surface active");
        }
    }
    Shadow lighting(Ped id) {
        try {
            Shadow contact{.09f,.05f,0,.24f};
            if(flag(Inside,{id.lo,id.hi})) return contact;
            unsigned hour=(unsigned)invoke(Hours).out[0], minute=(unsigned)invoke(Minutes).out[0];
            if(hour<6 || hour>=18 || minute>=60) return contact;
            float t=(hour+minute/60.f-6.f)*.26179939f;
            float day=std::min(1.f,sinf(t)*4);
            return {-.86f*cosf(t)*day,.05f+.3f*day,0,.24f+.19f*day};
        } catch(...) { return {}; }
    }
    Ped target(Ped player) {
        if(!player) return {};
        if(invoke(Model,{player.lo,player.hi}).out[0]==luciaModel) return player;
        // The partner may already be loaded during ordinary single-player
        // play. Never request a spawn or write to the controlled character.
        constexpr unsigned jason=0x072b3ff4u,lucia=0xd058819fu;
        if(!pass || !hashes[Protagonist] ||
           (unsigned)invoke(Protagonist,{0}).out[0]!=jason) return {};
        auto verified=[&](Call c)->Ped {
            Ped id{c.out[0],c.out[1]};
            if(!id || id==player || !flag(Exists,{id.lo,id.hi}) ||
                invoke(Model,{id.lo,id.hi}).out[0]!=luciaModel) return {};
            return id;
        };
        if(hashes[Partner]) try {
            auto partner=verified(invoke(Partner,{},2));
            if(partner) return partner;
        } catch(...) {}
        if(!hashes[Ready] || !hashes[Character] || !hashes[CharacterPed] ||
           !flag(Ready,{lucia})) return {};
        auto handle=invoke(Character,{lucia},2);
        if(!handle.out[0] && !handle.out[1]) return {};
        return verified(invoke(CharacterPed,{handle.out[0],handle.out[1]},2));
    }
    bool sample() {
        if(toggle.exchange(false)) enabled=!enabled;
        if(!enabled || flag(Switch) || flag(Fade)) return false;
        bool menuPause=false;
        if(pass && hidden && hashes[Paused]) try {menuPause=flag(Paused);} catch(...) {}
        if(!menuPause && flag(Scene)) return false;
        int menu=0;
        if(!pass && api->menu && api->menu(api->ctx,&menu)==0 && menu) return false;
        auto player=invoke(Player,{},2);
        Ped controlled{player.out[0],player.out[1]};
        Ped id=target(controlled);
        if(!id) return false;
        auto [l,h]=id;
        if(menuPause && hidden==id && tracking==id) {
            std::lock_guard lock(guard);
            if(pending.time && shown) { paused=true; return true; }
        }
        bool riding=flag(Riding,{l,h,1,0,0});
        if(riding && !pass) return false;
        if(id!=tracking) {
            suspend();
            if(hidden) return false;
            for(unsigned i=0;i<15;i++) {
                indices[i]=(unsigned)invoke(Bone,{l,h,nameKey(joints[i])}).out[0];
                if(indices[i]>=2048 || std::find(indices,indices+i,indices[i])!=indices+i) return false;
            }
            resolveHands(id);
            resolveFace(id);
            tracking=id;
            reportedFace=false;
            if(id!=controlled) log("Lucia | tracking partner");
        }
        unsigned alpha=(unsigned)invoke(Alpha,{l,h}).out[0];
        // The game can reset opacity during an on-foot outfit update. Keep
        // ownership only while the same player still has a fresh canvas.
        bool reset=hidden && alpha==255 && (recent() || (pass && hidden==id));
        if(!reset && alpha!=(hidden?0u:255u)) return false;
        if(!pass && flag(Occluded,{l,h})) return recent();
        Snapshot s{};
        Vec origin{};
        try {
            for(int i=0;i<15;i++) {
                Vec p=vector(World,{l,h,indices[i]});
                if(!i) origin=p;
                s.pose[i]=p-origin;
                require(s.pose[i].length()<1.8f);
            }
            float spine=s.pose[2].length();
            require(spine>.35f && spine<1.05f);
        } catch(...) {return pass && recent();}
        for(int j=0;j<2;j++) if(trackedHands&(1u<<j)) {
            try {
                for(int k=0;k<14;k++) {
                    Vec q=vector(World,{l,h,digitIndices[j][k]})-origin;
                    require((q-s.pose[5+3*j]).length()<.28f);
                    s.hands.side[j][k]=q;
                }
                s.hands.mask|=1u<<j;
            } catch(...) { /* Fall back per hand, without switching the actor. */ }
        }
        sampleFace(s,id,origin);
        s.face.seated=riding;
        try {sampleDamage(id);} catch(...) {}
        s.effects=effects;
        if(!reportedFace) {
            log(s.face.hasMouth?"Lucia | tracking central lips":
                s.face.hasLips?"Lucia | tracking lip corners":
                s.face.rotated?"Lucia | tracking head rotation":
                s.face.hasNeck?"Lucia | tracking head and neck only":"Lucia | tracking head only");
            reportedFace=true;
        }
        s.pelvisZ=origin.z;
        if(!riding) {
            s.shadow=lighting(id);
            try {s.airborne=flag(Air,{l,h});} catch(...) {}
        }
        try {
            Vec pos=vector(CamPos)-origin, angles=vector(CamRot,{2});
            float fov=std::bit_cast<float>((unsigned)invoke(Fov).out[0]);
            s.camera=Camera::make(pos,angles,fov);
            bool driver=riding && id==controlled;
            Vec drawn{};
            if(driver && hashes[DrawnPosition]) try {
                drawn=vector(DrawnPosition,{l,h,indices[0]});
            } catch(...) {}
            if(seat.update(s.camera,driver,origin,drawn) && !reportedSeat) {
                log("Lucia | aligned seated pose to rendered pelvis");
                reportedSeat=true;
            }
        } catch(...) {return recent();}
        if(pass && id==controlled && hashes[Phone] && std::min((s.pose[5]-s.camera.pos).length(),
                                             (s.pose[8]-s.camera.pos).length())<.85f) {
            try {s.effects.phone=flag(Phone,{l,h});} catch(...) {}
        }
        s.time=GetTickCount64();
        bool ready;
        {
            std::lock_guard lock(guard);
            if(!paused && s.time>lastShown+150) shown=0;
            paused=false;
            s.epoch=epoch; pending=s;
            ready=shown>=2;
        }
        if(!ready) restore();
        else if(reset) opacity(id,0);
        else if(!hidden) {
            hidden=id;
            opacity(id,0);
            log(pass?"Lucia | scene active, Ctrl+F8 to restore":"Lucia | canvas active, Ctrl+F8 to restore");
        }
        return true;
    }
    void animate(Snapshot& s,std::vector<Point>& points) {
        skin(mesh(),s.pose,points,s.hands,s.face,s.effects.phone);
        if(s.shadow.opacity<=0) {groundEpoch=0; return;}
        float ankle=std::min(s.pose[11].z,s.pose[14].z);
        float sole=ankle;
        for(auto& q:points) sole=std::min(sole,q.pos.z);
        if(!s.airborne) {
            worldFloor=s.pelvisZ+sole;
            groundEpoch=s.epoch;
        }
        // Keep the receiver at takeoff altitude while the feet rise.
        if(groundEpoch!=s.epoch || ankle-sole>.23f) {s.shadow.opacity=0; return;}
        s.shadow.floor=worldFloor-s.pelvisZ;
        if(s.camera.pos.z<=s.shadow.floor+.05f || sole-s.shadow.floor>6.f) s.shadow.opacity=0;
    }
    unsigned record(const Recording& cmd) {
        Snapshot s;
        bool freeze=false,canRepeat=false;
        {
            std::lock_guard lock(guard);
            s=pending;
            if(!s.time) return 0;
            auto now=GetTickCount64(),esc=escape.load();
            // Esc can suspend script ticks before the first pause sample.
            freeze=paused || (esc && s.time<=esc+120 && now<=esc+1500 && now>s.time+70);
            canRepeat=shown>=2 && (freeze || now<=lastFresh+100);
            if(!freeze && now>s.time+150) return 0;
        }
        bool repeat=freeze || !cmd.scene;
        if(!repeat) try {animate(s,pass->animated);}
        catch(...) {repeat=true;}
        if(repeat) {
            if(!canRepeat) return 0;
            pass->repeat(cmd);
        } else pass->draw(cmd,s.camera,s.shadow,s.effects);
        std::lock_guard lock(guard);
        if(s.epoch!=epoch || (!freeze && GetTickCount64()>s.time+150)) return 0;
        lastShown=GetTickCount64();
        if(!repeat) lastFresh=lastShown;
        shown=std::min(2u,shown+1);
        return 1;
    }
    void draw(const Canvas* ui) {
        Snapshot s;
        {
            std::lock_guard lock(guard);
            s=pending;
        }
        if(!s.time || GetTickCount64()>s.time+150) return;
        require(ui && ui->size>=sizeof(Canvas) && ui->create && ui->update && ui->draw &&
                ui->width>0 && ui->height>0);
        animate(s,studio->animated);
        float aspect=ui->width/ui->height;
        Rect crop;
        for(auto& q:studio->animated) {
            crop.include(s.camera,aspect,q.pos);
        }
        // Only cast onto a plausible plane beneath the feet. This separate
        // canvas has no access to the world's shadow maps or depth buffer.
        if(s.camera.forward.z>.15f) s.shadow.opacity=0;
        if(s.shadow.opacity>0) {
            Rect ground;
            for(auto& q:studio->animated) ground.include(s.camera,aspect,s.shadow.project(q.pos));
            if(ground.y0<1 && ground.y1>0 && ground.x0<1 && ground.x1>0) {
                crop.x0=std::min(crop.x0,ground.x0); crop.y0=std::min(crop.y0,ground.y0);
                crop.x1=std::max(crop.x1,ground.x1); crop.y1=std::max(crop.y1,ground.y1);
            } else s.shadow.opacity=0;
        }
        crop.crop(ui->width,ui->height);
        // VISE limits each texture to 1024 per axis. Rasterize the visible
        // portion once, then split it without scaling down a close-up.
        float width=crop.width()*ui->width, height=crop.height()*ui->height;
        unsigned nx=width>side+.5f ? 2 : 1, ny=height>side+.5f ? 2 : 1;
        // Other mods can occupy the remaining canvas slots. Degrade the
        // resolution in that case without dropping the character.
        for(unsigned i=0;i<std::min(capacity,nx*ny);i++) {
            if(!canvas[i]) canvas[i]=ui->create(ui->ctx,side,side);
            if(!canvas[i]) { require(i>0); capacity=i; }
        }
        if(nx*ny>capacity) {
            if(width>height) ny=1;
            else nx=1;
            if(capacity==1) nx=ny=1;
        }
        unsigned w=nx*side, h=ny*side;
        pixels.resize(size_t(w)*h*4);
        studio->render(studio->animated.data(),crop.view(s.camera,aspect),w,h,pixels.data(),s.shadow);
        unsigned solid=0;
        for(size_t i=0;i<pixels.size();i+=4) {
            unsigned a=pixels[i+3];
            if(a>200) solid++;
            if(a && a<255) for(int j=0;j<3;j++)
                pixels[i+j]=(uint8_t)std::min(255u,pixels[i+j]*255u/a);
        }
        require(solid>800);
        for(unsigned i=0;i<nx*ny;i++) {
            auto* src=pixels.data()+((i/nx)*side*w+(i%nx)*side)*4;
            if(nx>1) {
                for(unsigned y=0;y<side;y++) memcpy(tile.data()+y*side*4,src+y*w*4,side*4);
                src=tile.data();
            }
            require(ui->update(ui->ctx,canvas[i],src,tile.size(),side*4)>0);
        }
        std::lock_guard lock(guard);
        if(s.epoch!=epoch || GetTickCount64()>s.time+150) return;
        for(unsigned i=0;i<nx*ny;i++) {
            float x=crop.x0*ui->width+(i%nx)*width/nx, y=crop.y0*ui->height+(i/nx)*height/ny;
            require(ui->draw(ui->ctx,canvas[i],x,y,width/nx,height/ny,1,1,1,1)>0);
        }
        lastShown=GetTickCount64();
        shown=std::min(2u,shown+1);
    }
    void detach() {
        if(connected) {bind(this,nullptr);connected=false;}
        if(tick.id) api->untick(api->ctx,tick);
        if(hud.id) api->unhud(api->ctx,hud);
        if(key.id) api->unkey(api->ctx,key);
    }
    void start() {
        for(int i=0;i<(int)std::size(names);i++) {
            bool found=api->resolve(api->ctx,text(names[i]),&hashes[i])==0 && hashes[i];
            if(i<Air) require(found);
            else if(!found) hashes[i]=0;
        }
        wchar_t root[32768];
        DWORD n=GetEnvironmentVariableW(L"JAXE_LAUNCHER_DIR",root,(DWORD)std::size(root));
        require(n && n<std::size(root));
        auto path=std::wstring(root)+L"\\character-previews\\lucia.jaxerig";
        std::ifstream f(path.c_str(),std::ios::binary|std::ios::ate);
        auto size=f.tellg();
        require(size>0 && size<=256*1024*1024);
        std::vector<uint8_t> file((size_t)size);
        f.seekg(0);
        require(bool(f.read((char*)file.data(),size)));
        auto address=GetProcAddress(GetModuleHandleW(nullptr),"jaxe_character_pass_v2");
        if(!address) address=GetProcAddress(GetModuleHandleW(nullptr),"jaxe_character_pass_v1");
        bind=std::bit_cast<Bind>(address);
        if(bind) pass=std::make_unique<ScenePass>(std::move(file));
        else studio=std::make_unique<Studio>(Data{file.data(),file.size()});
        require(api->key(api->ctx,[](void* user,unsigned vk,int down,unsigned mods) {
            if(vk==VK_F8 && down && mods==2) static_cast<Runtime*>(user)->toggle=true;
            if(vk==VK_ESCAPE && down) static_cast<Runtime*>(user)->escape=GetTickCount64();
        },this,&key)==0);
        if(bind) {
            connected=bind(this,[](void* user,ID3D12Device* device,ID3D12GraphicsCommandList* list,
                                   ID3D12Resource* back,ID3D12Resource* depth,void* context,Keep keep)->unsigned {
                auto& rt=*static_cast<Runtime*>(user);
                try {return rt.record({device,list,back,depth,context,keep});}
                catch(...) {
                    std::lock_guard lock(rt.guard);
                    rt.shown=0;
                    return 0;
                }
            })!=0;
            require(connected);
        } else require(api->hud(api->ctx,[](void* user,const Canvas* ui) {
            auto& rt=*static_cast<Runtime*>(user);
            try { rt.draw(ui); }
            catch(...) {
                std::lock_guard lock(rt.guard);
                rt.shown=0;
            }
        },this,&hud)==0);
        require(api->tick(api->ctx,[](void* user,double) {
            auto& rt=*static_cast<Runtime*>(user);
            try { if(rt.sample()) return; } catch(...) {}
            rt.suspend();
        },this,&tick)==0);
        log(pass?"Lucia | scene depth renderer ready":"Lucia | experimental overlay ready");
    }
};
static Runtime* run=nullptr;
} // namespace lucia

extern "C" __declspec(dllexport) int vise_plugin_init(const vise::Host* host, vise::Info* info) {
    if(!host || !info || host->major!=1 || host->minor<10 || host->size<sizeof(vise::Host)) return 2;
    *info={sizeof(*info),1,10,vise::text("Lucia Replacement"),vise::text("0.4"),vise::text("Jaxe")};
    wchar_t flag[2];
    if(GetEnvironmentVariableW(L"JAXE_LUCIA_RIG",flag,2)!=1 || flag[0]!=L'1') return 0;
    if(lucia::run || !host->log || !host->tick || !host->untick || !host->invoke || !host->resolve ||
       !host->hud || !host->unhud || !host->key || !host->unkey) return 3;
    std::unique_ptr<lucia::Runtime> rt;
    try {
        rt=std::make_unique<lucia::Runtime>(host);
        rt->start();
        lucia::run=rt.release();
        return 0;
    } catch(...) {
        if(rt) rt->detach();
        host->log(host->ctx,3,vise::text("Lucia | character, renderer or API unavailable"));
        return 7;
    }
}

extern "C" __declspec(dllexport) void vise_plugin_shutdown(const vise::Host*) {
    // VISE shutdown is not a script tick. Do not call game natives from here.
    std::unique_ptr<lucia::Runtime> rt(lucia::run);
    lucia::run=nullptr;
    if(rt) rt->detach();
}
