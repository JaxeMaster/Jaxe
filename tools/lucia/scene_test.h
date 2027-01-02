#pragma once
// Offline D3D12 host for the same binary and callback as the presenter.
#include <bit>
#include <d3d12.h>
#include <wrl/client.h>
using Microsoft::WRL::ComPtr;
using KeepObject=void(*)(void*,IUnknown*);
using Record=unsigned(*)(void*,ID3D12Device*,ID3D12GraphicsCommandList*,ID3D12Resource*,
                         ID3D12Resource*,void*,KeepObject);
static Record renderer=nullptr;
extern "C" __declspec(dllexport) unsigned jaxe_character_pass_v2(void* owner,Record callback) {
    assert(owner && bool(renderer)!=bool(callback));
    renderer=callback;
    return 1;
}

struct SceneFixture {
    static constexpr unsigned W=1280,H=720, DW=1024,DH=576;
    using Picture=std::vector<uint32_t>;
    using Resource=ComPtr<ID3D12Resource>;
    ComPtr<ID3D12Device> device;
    ComPtr<ID3D12CommandQueue> queue;
    ComPtr<ID3D12Fence> fence;
    ComPtr<ID3D12DescriptorHeap> rtv;
    unsigned submitted=0;
    Resource target,depth,readback;
    static void ok(HRESULT result) {if(FAILED(result)) printf("D3D12 error %08lx\n",result);assert(SUCCEEDED(result));}
    Resource make(D3D12_HEAP_TYPE type,D3D12_RESOURCE_DESC desc,D3D12_RESOURCE_STATES state) {
        Resource res;
        D3D12_HEAP_PROPERTIES heap{type};
        ok(device->CreateCommittedResource(&heap,D3D12_HEAP_FLAG_NONE,&desc,state,nullptr,IID_PPV_ARGS(&res)));
        return res;
    }
    SceneFixture() {
        ok(D3D12CreateDevice(nullptr,D3D_FEATURE_LEVEL_11_0,IID_PPV_ARGS(&device)));
        D3D12_COMMAND_QUEUE_DESC q{};
        ok(device->CreateCommandQueue(&q,IID_PPV_ARGS(&queue)));
        ok(device->CreateFence(0,D3D12_FENCE_FLAG_NONE,IID_PPV_ARGS(&fence)));
        D3D12_DESCRIPTOR_HEAP_DESC heap{D3D12_DESCRIPTOR_HEAP_TYPE_RTV,1};
        ok(device->CreateDescriptorHeap(&heap,IID_PPV_ARGS(&rtv)));
        target=make(D3D12_HEAP_TYPE_DEFAULT,{D3D12_RESOURCE_DIMENSION_TEXTURE2D,0,W,H,1,1,
            DXGI_FORMAT_R8G8B8A8_UNORM,{1,0},D3D12_TEXTURE_LAYOUT_UNKNOWN,D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET},
            D3D12_RESOURCE_STATE_RENDER_TARGET);
        device->CreateRenderTargetView(target.Get(),nullptr,rtv->GetCPUDescriptorHandleForHeapStart());
        D3D12_RESOURCE_DESC d{D3D12_RESOURCE_DIMENSION_BUFFER,0,W*H*4,1,1,1,
                              DXGI_FORMAT_UNKNOWN,{1,0},D3D12_TEXTURE_LAYOUT_ROW_MAJOR};
        readback=make(D3D12_HEAP_TYPE_READBACK,d,D3D12_RESOURCE_STATE_COPY_DEST);
        d.Width=512+4*DW*DH;
        depth=make(D3D12_HEAP_TYPE_UPLOAD,d,D3D12_RESOURCE_STATE_GENERIC_READ);
    }
    static bool obstacle(unsigned x,unsigned y) {
        return (y>=385 && y<425) || (x>=545 && x<595 && y>245);
    }
    Picture frame(bool obstruct,bool panel,bool reverse=true) {
        using namespace lucia;
        uint32_t* data=nullptr;
        ok(depth->Map(0,nullptr,(void**)&data));
        data[0]=DW;data[1]=DH;data[2]=DW*4;data[3]=reverse;
        constexpr float nearZ=.1f, farZ=100.f;
        data[4]=std::bit_cast<unsigned>(nearZ);data[5]=std::bit_cast<unsigned>(farZ);
        auto cam=Camera::make(f.eye,f.angles,f.degrees);
        for(unsigned y=0;y<DH;y++) {
            Vec ray=cam.forward+cam.up*((.5f-(y+.5f)/DH)/cam.focal);
            float ground=ray.z<-.001f ? (-1.005f-f.eye.z)/ray.z : farZ;
            for(unsigned x=0;x<DW;x++) {
                float z=obstruct && obstacle(x*W/DW,y*H/DH)?1.2f:std::min(farZ,ground);
                float t=(1-nearZ/z)/(1-nearZ/farZ);
                data[128+y*DW+x]=std::bit_cast<unsigned>(reverse?1-t:t);
            }
        }
        depth->Unmap(0,nullptr);
        ComPtr<ID3D12CommandAllocator> alloc;
        ComPtr<ID3D12GraphicsCommandList> list;
        ok(device->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT,IID_PPV_ARGS(&alloc)));
        ok(device->CreateCommandList(0,D3D12_COMMAND_LIST_TYPE_DIRECT,alloc.Get(),nullptr,IID_PPV_ARGS(&list)));
        float base[]={.68f,.68f,.68f,1};
        auto out=rtv->GetCPUDescriptorHandleForHeapStart();
        list->ClearRenderTargetView(out,base,0,nullptr);
        std::vector<ComPtr<IUnknown>> retained;
        f.tick(f.user,.016);
        auto result=renderer(f.user,device.Get(),list.Get(),target.Get(),f.noDepth?nullptr:depth.Get(),&retained,
            [](void* owner,IUnknown* p){static_cast<std::vector<ComPtr<IUnknown>>*>(owner)->emplace_back(p);});
        if(result) ++f.drawn;
        if(panel) {
            float green[]={0,1,0,1};
            D3D12_RECT rect{605,100,690,300};
            list->ClearRenderTargetView(out,green,1,&rect);
        }
        D3D12_RESOURCE_BARRIER b{};
        b.Transition={target.Get(),0,D3D12_RESOURCE_STATE_RENDER_TARGET,D3D12_RESOURCE_STATE_COPY_SOURCE};
        list->ResourceBarrier(1,&b);
        D3D12_TEXTURE_COPY_LOCATION dst{readback.Get(),D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT};
        dst.PlacedFootprint={0,{DXGI_FORMAT_R8G8B8A8_UNORM,W,H,1,W*4}};
        D3D12_TEXTURE_COPY_LOCATION src{target.Get(),D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX};
        list->CopyTextureRegion(&dst,0,0,0,&src,nullptr);
        std::swap(b.Transition.StateBefore,b.Transition.StateAfter);
        list->ResourceBarrier(1,&b);
        ok(list->Close());
        ID3D12CommandList* batch[]={list.Get()};
        queue->ExecuteCommandLists(1,batch);
        ok(queue->Signal(fence.Get(),++submitted));
        ok(fence->SetEventOnCompletion(submitted,nullptr));
        ok(device->GetDeviceRemovedReason());
        ok(readback->Map(0,nullptr,(void**)&data));
        Picture picture(data,data+W*H);
        readback->Unmap(0,nullptr);
        return picture;
    }
    static unsigned shadow(const Picture& image) {
        unsigned n=0;
        for(unsigned i=W*(H*3/4);i<W*H;i++) {
            unsigned pixel=image[i]&0xffffff;
            if(pixel==0x636363 || pixel==0x626262 || pixel==0x646464) n++;
        }
        return n;
    }
    void run() {
        f.eye={0,-2.8f,.74f}; f.angles.x=-.26f;
        frame(false,false);
        frame(false,false);
        auto clear=frame(false,false);
        f.tick(f.user,.016);
        assert(f.alpha==0 && !f.hud);
        auto blocked=frame(true,false);
        auto hud=frame(true,true,false);
        unsigned hidden=0,visible=0,covered=0,incorrect=0;
        for(unsigned y=0;y<H;y++) for(unsigned x=0;x<W;x++) {
            unsigned i=y*W+x;
            if(x>=605 && x<690 && y>=100 && y<300) {
                assert(hud[i]==0xff00ff00u);
                if(clear[i]!=clear[0]) ++covered;
            }
            if(clear[i]==clear[0]) continue;
            if(obstacle(x,y) && obstacle(x-2,y-2) && obstacle(x+2,y+2)) {
                if(blocked[i]!=clear[0] && incorrect++<5)
                    printf("Unexpected foreground pixel %u,%u %08x base %08x\n",x,y,blocked[i],clear[0]);
                hidden++;
            } else if(!obstacle(x,y) && !obstacle(x-2,y-2) && !obstacle(x+2,y+2)) {
                if(blocked[i]==clear[i]) visible++;
            }
        }
        printf("Scene occluded %u retained %u under HUD %u\n",hidden,visible,covered);
        printf("Incorrect %u\n",incorrect);
        assert(!incorrect && hidden>2000 && visible>6000 && covered>1000);
        auto normal=frame(true,false,false);
        unsigned delta=0;
        for(unsigned i=0;i<normal.size();i++) if(normal[i]!=blocked[i]) delta++;
        assert(delta<100);
        puts("PASS foreground, clear pixels, HUD order, both depth conventions");
        auto axes=torso(f.pose);
        f.upper=f.pose[2]+axes.z*.095f+axes.x*.063f-axes.y*.014f;
        f.lower=f.upper-axes.y*.012f;
        auto turned=frame(false,false);
        f.upper=f.lower={};
        auto neutral=frame(false,false);
        assert(f.alpha==0 && neutral==clear && turned!=clear);
        puts("PASS live lip samples turn the rendered head and lost landmarks restore neutral pose");
        f.rotation={0,0,.2f};
        auto start=frame(false,false);
        f.rotation.z+=.51f;
        auto turn=frame(false,false);
        assert(start!=turn);
        f.rotation={};
        assert(frame(false,false)==clear);
        puts("PASS head turns with the rendered bone when lip channels are missing");
        f.hp=87;
        auto injured=frame(false,false);
        unsigned changed=0;
        for(unsigned i=0;i<W*H;i++) if(injured[i]!=clear[i]) changed++;
        printf("Damage changed %u pixels\n",changed);
        assert(changed>5 && changed<1500);
        assert(frame(false,false)==injured);
        f.hp=100;
        assert(frame(false,false)==clear);
        puts("PASS damage persists and clears on healing");
        frame(true,false);
        f.noDepth=true;
        assert(frame(false,false)==blocked && f.alpha==0);
        f.paused=true; Sleep(180);
        assert(frame(false,false)==blocked && f.alpha==0);
        f.noDepth=false;f.paused=false;
        assert(frame(false,false)==clear && f.alpha==0);
        f.dropPose=true;
        assert(frame(false,false)==clear && f.alpha==0);
        f.dropPose=false;
        puts("PASS missing depth reuses occluded image, pause, resume and one lost pose");
        if(f.hands.mask==3) {
            auto oldEye=f.eye,oldAngles=f.angles;
            f.eye=f.pose[5]+Vec{0,-.38f,.04f};f.angles={};
            auto hand=frame(false,false);
            f.phone=true;
            auto grip=frame(false,false);
            assert(hand!=grip);
            for(unsigned i=0;i<18;i++) {
                f.noDepth=(i%3)==1;
                f.dropPose=(i%3)==2;
                assert(frame(false,false)==grip && f.alpha==0);
            }
            f.noDepth=f.dropPose=f.phone=false;
            assert(frame(false,false)==hand);
            f.eye=oldEye; f.angles=oldAngles;
            puts("PASS phone grip, 18 frames with intermittent depth and pose loss, phone closed");
        }
        f.airborne=true;
        for(auto& q:f.pose) q.z+=.35f;
        auto air=frame(false,false);
        for(auto& q:f.pose) q.z-=.35f;
        f.airborne=false;
        printf("Shadow pixels on ground %u during jump %u\n",shadow(clear),shadow(air));
        assert(shadow(clear)>70 && shadow(air)>70 && clear!=air);
        auto landed=frame(false,false);
        assert(shadow(landed)>70);
        puts("PASS jump and landing with a fixed ground receiver");
        f.riding=true; f.occluded=true;
        f.alpha=255;
        unsigned before=f.drawn;
        frame(true,false);
        assert(f.alpha==0 && f.drawn==before+1);
        for(unsigned j:{9u,12u}) {
            f.pose[j+1]=f.pose[j]+Vec{0,.39f,-.04f};
            f.pose[j+2]=f.pose[j+1]+Vec{0,.11f,-.36f};
        }
        auto seated=frame(true,false);
        assert(f.alpha==0 && f.drawn==before+2 && seated!=blocked);
        // The script pose sometimes advances a tick ahead of the visible car.
        // Compare the actual silhouette with the seated reference throughout.
        unsigned worst=0;
        for(unsigned j=1;j<=16;j++) {
            f.travel.x=.5f*j;
            f.simulationLead.x=j%3==2?.375f:0;
            auto moving=frame(true,false);
            unsigned mismatch=0;
            for(unsigned k=0;k<moving.size();k++)
                mismatch+=(moving[k]==seated.front())!=(seated[k]==seated.front());
            worst=std::max(worst,mismatch);
        }
        printf("Seated silhouette max difference %u pixels in 16 moving frames\n",worst);
        assert(worst<100 && f.drawnPositions>=16 && f.alpha==0);
        f.travel=f.simulationLead={};
        f.riding=false; f.occluded=false;
        auto controlled=frame(false,false); assert(f.alpha==0);
        puts("PASS door entry, seated/occluded pose, exit, same-player alpha reset");
        f.switching=true;f.onPlayer=false;
        auto absent=frame(false,false);
        assert(controlled!=absent && std::all_of(absent.begin(),absent.end(),
               [&](unsigned pixel){return pixel==absent.front();}));
        assert(f.alpha==255 && f.partnerQueries==0);
        f.switching=false;f.partner=true;
        for(unsigned i=0;i<3;i++) frame(false,false);
        assert(frame(false,false)==controlled && f.alpha==0 && f.partnerQueries>0 && !f.jasonWrites);
        auto partnerBlocked=frame(true,false);
        assert(partnerBlocked!=controlled && partnerBlocked!=absent);
        f.partner=false;f.persistent=true;
        assert(frame(true,false)==partnerBlocked && f.alpha==0);
        f.persistent=false;f.wrongPartner=true;
        unsigned previous=f.drawn;
        assert(frame(false,false)==absent && f.alpha==255 && f.drawn==previous);
        f.wrongPartner=false;
        assert(frame(false,false)==absent && f.alpha==255);
        f.onPlayer=true;
        for(unsigned i=0;i<3;i++) frame(false,false);
        assert(frame(false,false)==controlled && f.alpha==0 && !f.jasonWrites);
        puts("PASS Jason unchanged, matching Lucia pixels, partner occlusion, persistent lookup, unload and return");
        Sleep(180); f.tick(f.user,.016); assert(f.alpha==255);
        puts("PASS missing scene draw releases the original player");
    }
};
