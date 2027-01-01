#pragma once
#include "studio.h"
#include "projection.h"
#include <bit>
#include <d3d12.h>
#include "scene_shade.h"
#include "scene_cover.h"
#include "scene_composite.h"
#include "scene_project.h"

namespace lucia {
// v2 may ask for a repeat with a null scene. v1 always supplies depth.
// The callback may borrow the back buffer only for this recording. Keep
// supplies a host COM reference through completion of this command list.
using Keep=void(*)(void*,IUnknown*);
using Draw=unsigned(*)(void*,ID3D12Device*,ID3D12GraphicsCommandList*,ID3D12Resource*,
                       ID3D12Resource*,void*,Keep);
using Bind=unsigned(*)(void*,Draw);
using Resource=ComPtr<ID3D12Resource>;
using Heap=ComPtr<ID3D12DescriptorHeap>;
using Pipeline=ComPtr<ID3D12PipelineState>;
struct Recording {
    ID3D12Device* device;
    ID3D12GraphicsCommandList* list;
    ID3D12Resource* back;
    ID3D12Resource* scene;
    void* owner;
    Keep keep;
    void hold(IUnknown* object) const {keep(owner,object);}
    void barrier(ID3D12Resource* p,D3D12_RESOURCE_STATES before,D3D12_RESOURCE_STATES after) const {
        D3D12_RESOURCE_BARRIER b{};
        b.Transition={p,D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,before,after};
        list->ResourceBarrier(1,&b);
    }
};
struct Effects {
    bool phone=false;
    // Surface anchors are in bind space, so marks follow the skinned mesh.
    Row hits[4]{};
};
class ScenePass {
    static constexpr DXGI_FORMAT rgba=DXGI_FORMAT_R8G8B8A8_UNORM;
    static constexpr DXGI_FORMAT z32=DXGI_FORMAT_D32_FLOAT;
    ID3D12Device* device=nullptr;
    unsigned width=0,height=0,step=0;
    DXGI_FORMAT format=DXGI_FORMAT_UNKNOWN;
    ComPtr<ID3D12RootSignature> root;
    Pipeline solid,transparent,finish;
    Heap views,rtv,dsv;
    Resource color,z,resolve,uv,indices;
    std::vector<Resource> maps;
    std::vector<uint8_t> source;
    bool uploaded=false;
    Heap heap(D3D12_DESCRIPTOR_HEAP_TYPE type,unsigned count) const {
        D3D12_DESCRIPTOR_HEAP_DESC desc{type,count};
        if(type==D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
            desc.Flags=D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE;
        Heap h;
        check(device->CreateDescriptorHeap(&desc,IID_PPV_ARGS(&h)));
        return h;
    }
    Resource make(D3D12_RESOURCE_DESC d,D3D12_RESOURCE_STATES state,bool upload=false) const {
        D3D12_HEAP_PROPERTIES heapProps{upload?D3D12_HEAP_TYPE_UPLOAD:D3D12_HEAP_TYPE_DEFAULT};
        Resource p;
        check(device->CreateCommittedResource(&heapProps,D3D12_HEAP_FLAG_NONE,&d,state,nullptr,IID_PPV_ARGS(&p)));
        return p;
    }
    Resource buffer(const void* data,size_t n) const {
        auto p=make({D3D12_RESOURCE_DIMENSION_BUFFER,0,n,1,1,1,DXGI_FORMAT_UNKNOWN,
                     {1,0},D3D12_TEXTURE_LAYOUT_ROW_MAJOR},D3D12_RESOURCE_STATE_GENERIC_READ,true);
        void* mapped=nullptr;
        D3D12_RANGE noRead{};
        check(p->Map(0,&noRead,&mapped));
        memcpy(mapped,data,n);
        p->Unmap(0,nullptr);
        return p;
    }
    void pipelines() {
        D3D12_DESCRIPTOR_RANGE mapsRange{D3D12_DESCRIPTOR_RANGE_TYPE_SRV,3,0,0,0};
        D3D12_ROOT_PARAMETER params[3]{};
        params[0].ParameterType=D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
        params[0].Constants={0,0,56};
        params[1].ParameterType=D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
        params[1].DescriptorTable={1,&mapsRange};
        params[1].ShaderVisibility=D3D12_SHADER_VISIBILITY_PIXEL;
        params[2].ParameterType=D3D12_ROOT_PARAMETER_TYPE_SRV;
        params[2].Descriptor={3,0};
        params[2].ShaderVisibility=D3D12_SHADER_VISIBILITY_PIXEL;
        D3D12_STATIC_SAMPLER_DESC samp{};
        samp.Filter=D3D12_FILTER_ANISOTROPIC;
        samp.AddressU=samp.AddressV=samp.AddressW=D3D12_TEXTURE_ADDRESS_MODE_WRAP;
        samp.MaxLOD=D3D12_FLOAT32_MAX; samp.MaxAnisotropy=8;
        samp.ComparisonFunc=D3D12_COMPARISON_FUNC_NEVER;
        samp.ShaderVisibility=D3D12_SHADER_VISIBILITY_PIXEL;
        D3D12_ROOT_SIGNATURE_DESC desc{3,params,1,&samp,D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT};
        ComPtr<ID3DBlob> blob;
        check(D3D12SerializeRootSignature(&desc,D3D_ROOT_SIGNATURE_VERSION_1,&blob,nullptr));
        check(device->CreateRootSignature(0,blob->GetBufferPointer(),blob->GetBufferSize(),IID_PPV_ARGS(&root)));
        D3D12_INPUT_ELEMENT_DESC attrs[]={
            {"POSITION",0,DXGI_FORMAT_R32G32B32_FLOAT,0,0},
            {"NORMAL",0,DXGI_FORMAT_R32G32B32_FLOAT,0,12},
            {"TEXCOORD",0,DXGI_FORMAT_R32G32_FLOAT,1,24},
            {"TEXCOORD",1,DXGI_FORMAT_R32G32B32_FLOAT,1,0}
        };
        D3D12_GRAPHICS_PIPELINE_STATE_DESC p{};
        p.pRootSignature=root.Get();
        p.InputLayout={attrs,4};
        p.PrimitiveTopologyType=D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
        p.VS={scene_projectBytes,sizeof(scene_projectBytes)};
        p.PS={scene_shadeBytes,sizeof(scene_shadeBytes)};
        p.RasterizerState.FillMode=D3D12_FILL_MODE_SOLID;
        p.RasterizerState.CullMode=D3D12_CULL_MODE_NONE;
        p.RasterizerState.DepthClipEnable=TRUE;
        p.RasterizerState.MultisampleEnable=TRUE;
        p.DepthStencilState.DepthEnable=TRUE;
        p.DepthStencilState.DepthWriteMask=D3D12_DEPTH_WRITE_MASK_ALL;
        p.DepthStencilState.DepthFunc=D3D12_COMPARISON_FUNC_LESS;
        auto& b=p.BlendState.RenderTarget[0];
        b={FALSE,FALSE,D3D12_BLEND_SRC_ALPHA,D3D12_BLEND_INV_SRC_ALPHA,D3D12_BLEND_OP_ADD,
           D3D12_BLEND_ONE,D3D12_BLEND_INV_SRC_ALPHA,D3D12_BLEND_OP_ADD,D3D12_LOGIC_OP_NOOP,
           D3D12_COLOR_WRITE_ENABLE_ALL};
        p.NumRenderTargets=1; p.RTVFormats[0]=rgba; p.DSVFormat=z32;
        p.SampleMask=~0u; p.SampleDesc={4,0};
        check(device->CreateGraphicsPipelineState(&p,IID_PPV_ARGS(&solid)));
        b.BlendEnable=TRUE;
        check(device->CreateGraphicsPipelineState(&p,IID_PPV_ARGS(&transparent)));
        p.VS={scene_coverBytes,sizeof(scene_coverBytes)};
        p.PS={scene_compositeBytes,sizeof(scene_compositeBytes)};
        p.InputLayout={};
        p.RasterizerState.MultisampleEnable=FALSE;
        p.DepthStencilState.DepthEnable=FALSE;
        p.DepthStencilState.DepthWriteMask=D3D12_DEPTH_WRITE_MASK_ZERO;
        p.DSVFormat=DXGI_FORMAT_UNKNOWN;
        p.RTVFormats[0]=format; p.SampleDesc.Count=1;
        b.SrcBlend=D3D12_BLEND_ONE;
        check(device->CreateGraphicsPipelineState(&p,IID_PPV_ARGS(&finish)));
    }
    void view(ID3D12Resource* texture,unsigned slot) const {
        auto cpu=views->GetCPUDescriptorHandleForHeapStart();
        cpu.ptr+=size_t(slot)*step;
        device->CreateShaderResourceView(texture,nullptr,cpu);
    }
    D3D12_GPU_DESCRIPTOR_HANDLE table(unsigned slot) const {
        auto gpu=views->GetGPUDescriptorHandleForHeapStart();
        gpu.ptr+=size_t(slot)*step;
        return gpu;
    }
    // Build the immutable mip chains once. Stage all copies before writing
    // any commands, so an allocation failure cannot leave a partial upload.
    struct Upload {
        Resource staging;
        std::vector<D3D12_PLACED_SUBRESOURCE_FOOTPRINT> levels;
    };
    void texture(Image image,unsigned kind,unsigned slot,std::vector<Upload>& batch) {
        unsigned w=std::max(1u,image.w),h=std::max(1u,image.h);
        unsigned count=std::bit_width(std::max(w,h));
        D3D12_RESOURCE_DESC desc{D3D12_RESOURCE_DIMENSION_TEXTURE2D,0,w,h,1,(UINT16)count,
            DXGI_FORMAT_B8G8R8A8_UNORM,{1,0}};
        maps.push_back(make(desc,D3D12_RESOURCE_STATE_COPY_DEST));
        view(maps.back().Get(),slot);
        auto& u=batch.emplace_back();
        u.levels.resize(count);
        UINT64 bytes=0;
        device->GetCopyableFootprints(&desc,0,count,0,u.levels.data(),nullptr,nullptr,&bytes);
        require(bytes>0 && bytes<(16u<<20));
        std::vector<uint8_t> data((size_t)bytes);
        uint32_t blank=kind==1?0xff8080ffu:0xffffffffu;
        const uint8_t* src=image.w ? image.bgra : (const uint8_t*)&blank;
        for(unsigned y=0;y<h;y++)
            memcpy(data.data()+y*u.levels[0].Footprint.RowPitch,src+y*w*4,w*4);
        for(unsigned level=1;level<count;level++) {
            auto& prev=u.levels[level-1]; auto& next=u.levels[level];
            auto& a=prev.Footprint; auto& b=next.Footprint;
            for(unsigned y=0;y<b.Height;y++) for(unsigned x=0;x<b.Width;x++) {
                auto p=data.data()+prev.Offset+y*2*a.RowPitch+x*8;
                unsigned v=a.Height>1?a.RowPitch:0, r=a.Width>1?4:0;
                for(unsigned c=0;c<4;c++)
                    data[next.Offset+y*b.RowPitch+x*4+c]=uint8_t((p[c]+p[c+r]+p[c+v]+p[c+v+r]+2)/4);
            }
        }
        u.staging=buffer(data.data(),data.size());
    }
    void targets() {
        D3D12_RESOURCE_DESC d{D3D12_RESOURCE_DIMENSION_TEXTURE2D,0,width,height,1,1,rgba,
            {4,0},D3D12_TEXTURE_LAYOUT_UNKNOWN,D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET};
        color=make(d,D3D12_RESOURCE_STATE_RENDER_TARGET);
        d.Flags=D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
        d.Format=z32;
        z=make(d,D3D12_RESOURCE_STATE_DEPTH_WRITE);
        d.Flags=D3D12_RESOURCE_FLAG_NONE; d.Format=rgba; d.SampleDesc.Count=1;
        resolve=make(d,D3D12_RESOURCE_STATE_RESOLVE_DEST);
        rtv=heap(D3D12_DESCRIPTOR_HEAP_TYPE_RTV,2);
        dsv=heap(D3D12_DESCRIPTOR_HEAP_TYPE_DSV,1);
        device->CreateRenderTargetView(color.Get(),nullptr,rtv->GetCPUDescriptorHandleForHeapStart());
        device->CreateDepthStencilView(z.Get(),nullptr,dsv->GetCPUDescriptorHandleForHeapStart());
        // A new heap on resize leaves old descriptors intact for earlier lists.
        views=heap(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,(unsigned)mesh.parts.size()*3+3);
        step=device->GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
        for(unsigned i=0;i<3;i++) view(resolve.Get(),i);
        for(unsigned i=0;i<maps.size();i++) view(maps[i].Get(),3+i);
    }
    void prepare(const Recording& cmd,unsigned w,unsigned h,DXGI_FORMAT fmt) {
        if(!device) device=cmd.device;
        require(device==cmd.device);
        if(!finish || fmt!=format) {
            format=fmt;
            try { pipelines(); } catch(...) {finish.Reset(); throw;}
        }
        if(!uploaded || w!=width || h!=height) {
            width=w; height=h;
            try { targets(); } catch(...) {width=height=0; throw;}
        }
        if(uploaded) return;
        maps.clear();
        uv=buffer(mesh.vertices.data(),mesh.vertices.size()*sizeof(Vertex));
        indices=buffer(mesh.indices.data(),mesh.indices.size()*4);
        std::vector<Upload> batch;
        for(auto& part:mesh.parts) for(unsigned j=0;j<3;j++)
            texture(part.maps[j],j,(unsigned)maps.size()+3,batch);
        for(unsigned i=0;i<batch.size();i++) {
            auto& u=batch[i];
            cmd.hold(u.staging.Get()); cmd.hold(maps[i].Get());
            for(unsigned k=0;k<u.levels.size();k++) {
                D3D12_TEXTURE_COPY_LOCATION dst{maps[i].Get(),D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX};
                dst.SubresourceIndex=k;
                D3D12_TEXTURE_COPY_LOCATION src{u.staging.Get(),D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT};
                src.PlacedFootprint=u.levels[k];
                cmd.list->CopyTextureRegion(&dst,0,0,0,&src,nullptr);
            }
            cmd.barrier(maps[i].Get(),D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE);
        }
        uploaded=true;
        for(auto& part:mesh.parts) for(auto& image:part.maps) image.bgra=nullptr;
        std::vector<uint8_t>().swap(source);
    }
public:
    Mesh mesh;
    std::vector<Point> animated;
    explicit ScenePass(std::vector<uint8_t> data):source(std::move(data)) {
        mesh.parse({source.data(),source.size()});
    }
    void repeat(const Recording& cmd) {
        auto desc=cmd.back->GetDesc();
        require(uploaded && device==cmd.device && format==desc.Format &&
                width==desc.Width && height==desc.Height && width && height);
        cmd.hold(root.Get()); cmd.hold(finish.Get()); cmd.hold(views.Get()); cmd.hold(resolve.Get());
        auto list=cmd.list;
        auto heap=views.Get();
        list->SetDescriptorHeaps(1,&heap);
        list->SetGraphicsRootSignature(root.Get());
        D3D12_VIEWPORT viewport{0,0,(float)width,(float)height,0,1};
        D3D12_RECT scissor{0,0,(LONG)width,(LONG)height};
        list->RSSetViewports(1,&viewport);
        list->RSSetScissorRects(1,&scissor);
        list->IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        auto target=rtv->GetCPUDescriptorHandleForHeapStart();
        target.ptr+=device->GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV);
        device->CreateRenderTargetView(cmd.back,nullptr,target);
        list->OMSetRenderTargets(1,&target,FALSE,nullptr);
        composite(cmd);
    }
    void draw(const Recording& cmd,const Camera& camera,Shadow shadow,const Effects& effects) {
        auto desc=cmd.back->GetDesc();
        require(desc.Width && desc.Width<=8192 && desc.Height && desc.Height<=4320 &&
                desc.SampleDesc.Count==1 && desc.DepthOrArraySize==1 && desc.MipLevels==1);
        unsigned w=(unsigned)desc.Width,h=desc.Height;
        float aspect=float(w)/h;
        Rect bounds;
        for(auto& q:animated) bounds.include(camera,aspect,q.pos);
        bounds.crop((float)w,(float)h);
        prepare(cmd,w,h,desc.Format);
        auto coords=buffer(animated.data(),animated.size()*sizeof(Point));
        // Retain every GPU reference on the host's list. The app owns the
        // swap-chain target and scene buffer through submission and reset.
        cmd.hold(root.Get()); cmd.hold(solid.Get()); cmd.hold(transparent.Get()); cmd.hold(finish.Get());
        cmd.hold(color.Get()); cmd.hold(z.Get()); cmd.hold(resolve.Get());
        cmd.hold(views.Get()); cmd.hold(uv.Get()); cmd.hold(indices.Get()); cmd.hold(coords.Get());
        for(auto& texture:maps) cmd.hold(texture.Get());

        auto list=cmd.list;
        auto out=rtv->GetCPUDescriptorHandleForHeapStart();
        auto depth=dsv->GetCPUDescriptorHandleForHeapStart();
        auto target=out;
        target.ptr+=device->GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV);
        device->CreateRenderTargetView(cmd.back,nullptr,target);
        float clear[4]{};
        list->ClearRenderTargetView(out,clear,0,nullptr);
        list->ClearDepthStencilView(depth,D3D12_CLEAR_FLAG_DEPTH,1,0,0,nullptr);
        list->OMSetRenderTargets(1,&out,FALSE,&depth);
        D3D12_VIEWPORT viewport{0,0,(float)w,(float)h,0,1};
        D3D12_RECT scissor{0,0,(LONG)w,(LONG)h};
        list->RSSetViewports(1,&viewport);
        list->RSSetScissorRects(1,&scissor);
        list->IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        unsigned n=(unsigned)animated.size();
        D3D12_VERTEX_BUFFER_VIEW vb[]={
            {coords->GetGPUVirtualAddress(),n*(UINT)sizeof(Point),sizeof(Point)},
            {uv->GetGPUVirtualAddress(),n*(UINT)sizeof(Vertex),sizeof(Vertex)}
        };
        D3D12_INDEX_BUFFER_VIEW ib{indices->GetGPUVirtualAddress(),(UINT)mesh.indices.size()*4,DXGI_FORMAT_R32_UINT};
        list->IASetVertexBuffers(0,2,vb);
        list->IASetIndexBuffer(&ib);
        auto heap=views.Get();
        list->SetDescriptorHeaps(1,&heap);
        list->SetGraphicsRootSignature(root.Get());
        list->SetGraphicsRootShaderResourceView(2,cmd.scene->GetGPUVirtualAddress());
        struct Constants {FrameData frame; float inv[4]; Row hits[4];};
        static_assert(sizeof(Constants)==56*4);
        View view=Rect{0,0,1,1}.view(camera,aspect);
        Constants c={{view},{1.f/w,1.f/h,effects.phone?1.f:0.f}};
        memcpy(c.hits,effects.hits,sizeof(c.hits));
        for(int pass=shadow.opacity>0?0:1;pass<=1;pass++) {
            for(unsigned i=0;i<mesh.parts.size();i++) {
                auto& p=mesh.parts[i];
                if(pass==0) {
                    if(p.surface[3]==2) continue;
                    c.frame={view,{shadow.dx,shadow.dy,shadow.floor,shadow.opacity},{0,0,0,-1}};
                } else {
                    memcpy(c.frame.tint,p.tint,sizeof(p.tint));
                    memcpy(c.frame.surface,p.surface,sizeof(p.surface));
                }
                list->SetPipelineState(pass && p.surface[3]==2 ? transparent.Get() : solid.Get());
                list->SetGraphicsRoot32BitConstants(0,56,&c,0);
                list->SetGraphicsRootDescriptorTable(1,table(3+i*3));
                list->DrawIndexedInstanced(p.count,1,p.first,0,0);
            }
        }
        list->OMSetRenderTargets(1,&target,FALSE,nullptr);
        cmd.barrier(color.Get(),D3D12_RESOURCE_STATE_RENDER_TARGET,D3D12_RESOURCE_STATE_RESOLVE_SOURCE);
        list->ResolveSubresource(resolve.Get(),0,color.Get(),0,rgba);
        cmd.barrier(color.Get(),D3D12_RESOURCE_STATE_RESOLVE_SOURCE,D3D12_RESOURCE_STATE_RENDER_TARGET);
        composite(cmd);
    }
private:
    void composite(const Recording& cmd) {
        auto list=cmd.list;
        cmd.barrier(resolve.Get(),D3D12_RESOURCE_STATE_RESOLVE_DEST,D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE);
        list->SetPipelineState(finish.Get());
        list->SetGraphicsRootDescriptorTable(1,table(0));
        list->DrawInstanced(3,1,0,0);
        cmd.barrier(resolve.Get(),D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,D3D12_RESOURCE_STATE_RESOLVE_DEST);
    }
};
} // namespace lucia
