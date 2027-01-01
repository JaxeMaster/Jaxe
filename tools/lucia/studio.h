#pragma once
#define NOMINMAX
#include <d3d11.h>
#include <wrl/client.h>
#include <memory>
#include "rig.h"
#include "project.h"
#include "shade.h"

namespace lucia {
using Microsoft::WRL::ComPtr;
inline void check(HRESULT hr) { require(SUCCEEDED(hr)); }
struct FrameData { View view; float tint[4], surface[4]; };
struct Shadow {
    float dx,dy,floor,opacity;
    Vec project(Vec p) const { return {p.x+(p.z-floor)*dx,p.y+(p.z-floor)*dy,floor}; }
};
class Studio {
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> ctx;
    ComPtr<ID3D11RenderTargetView> target;
    ComPtr<ID3D11DepthStencilView> depth;
    ComPtr<ID3D11Texture2D> color, resolved, download;
    ComPtr<ID3D11Buffer> coords, constants;
    ComPtr<ID3D11BlendState> blend;
    std::vector<std::array<ComPtr<ID3D11ShaderResourceView>,3>> maps;
    unsigned width=0, height=0;
    static constexpr auto format=DXGI_FORMAT_R8G8B8A8_UNORM;
    ComPtr<ID3D11Texture2D> texture(D3D11_TEXTURE2D_DESC desc) {
        ComPtr<ID3D11Texture2D> out;
        check(device->CreateTexture2D(&desc,nullptr,&out));
        return out;
    }
    ComPtr<ID3D11Buffer> buffer(UINT bytes, UINT type, const void* src=nullptr) {
        D3D11_BUFFER_DESC desc={bytes,D3D11_USAGE_DEFAULT,type};
        D3D11_SUBRESOURCE_DATA data={src};
        ComPtr<ID3D11Buffer> out;
        check(device->CreateBuffer(&desc,src?&data:nullptr,&out));
        return out;
    }
    void resize(unsigned w,unsigned h) {
        require(w && h && w<=2048 && h<=2048);
        D3D11_VIEWPORT vp={0,0,(float)w,(float)h,0,1};
        ctx->RSSetViewports(1,&vp);
        // Keep the largest target while the camera crosses a tile boundary.
        if(w<=width && h<=height) return;
        w=std::max(w,width); h=std::max(h,height);
        width=height=0;
        ctx->OMSetRenderTargets(0,nullptr,nullptr);
        D3D11_TEXTURE2D_DESC d={w,h,1,1,format,{4,0},D3D11_USAGE_DEFAULT,D3D11_BIND_RENDER_TARGET};
        color=texture(d);
        check(device->CreateRenderTargetView(color.Get(),nullptr,target.ReleaseAndGetAddressOf()));
        d.Format=DXGI_FORMAT_D24_UNORM_S8_UINT;
        d.BindFlags=D3D11_BIND_DEPTH_STENCIL;
        auto z=texture(d);
        check(device->CreateDepthStencilView(z.Get(),nullptr,depth.ReleaseAndGetAddressOf()));
        d.Format=format; d.SampleDesc.Count=1; d.BindFlags=0;
        resolved=texture(d);
        d.Usage=D3D11_USAGE_STAGING; d.CPUAccessFlags=D3D11_CPU_ACCESS_READ;
        download=texture(d);
        ctx->OMSetRenderTargets(1,target.GetAddressOf(),depth.Get());
        width=w; height=h;
    }
public:
    Mesh mesh;
    std::vector<Point> animated;
    explicit Studio(Data data) {
        mesh.parse(data);
        D3D_FEATURE_LEVEL level=D3D_FEATURE_LEVEL_11_0;
        check(D3D11CreateDevice(nullptr,D3D_DRIVER_TYPE_HARDWARE,nullptr,0,&level,1,D3D11_SDK_VERSION,
                                &device,nullptr,&ctx));
        ComPtr<ID3D11VertexShader> vs;
        ComPtr<ID3D11PixelShader> ps;
        check(device->CreateVertexShader(projectBytes,sizeof(projectBytes),nullptr,&vs));
        check(device->CreatePixelShader(shadeBytes,sizeof(shadeBytes),nullptr,&ps));
        ctx->VSSetShader(vs.Get(),nullptr,0);
        ctx->PSSetShader(ps.Get(),nullptr,0);
        D3D11_INPUT_ELEMENT_DESC elements[]={
            {"POSITION",0,DXGI_FORMAT_R32G32B32_FLOAT,0,0},
            {"NORMAL",0,DXGI_FORMAT_R32G32B32_FLOAT,0,12},
            {"TEXCOORD",0,DXGI_FORMAT_R32G32_FLOAT,1,24}
        };
        ComPtr<ID3D11InputLayout> layout;
        check(device->CreateInputLayout(elements,3,projectBytes,sizeof(projectBytes),&layout));
        ctx->IASetInputLayout(layout.Get());
        ctx->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        unsigned n=(unsigned)mesh.vertices.size();
        coords=buffer(n*sizeof(Point),D3D11_BIND_VERTEX_BUFFER);
        auto uv=buffer(n*sizeof(Vertex),D3D11_BIND_VERTEX_BUFFER,mesh.vertices.data());
        auto idx=buffer((UINT)mesh.indices.size()*4,D3D11_BIND_INDEX_BUFFER,mesh.indices.data());
        UINT strides[]={sizeof(Point),sizeof(Vertex)}, offsets[]={0,0};
        ID3D11Buffer* streams[]={coords.Get(),uv.Get()};
        ctx->IASetVertexBuffers(0,2,streams,strides,offsets);
        ctx->IASetIndexBuffer(idx.Get(),DXGI_FORMAT_R32_UINT,0);
        constants=buffer(sizeof(FrameData),D3D11_BIND_CONSTANT_BUFFER);
        ctx->VSSetConstantBuffers(0,1,constants.GetAddressOf());
        ctx->PSSetConstantBuffers(0,1,constants.GetAddressOf());
        D3D11_RASTERIZER_DESC raster{};
        raster.FillMode=D3D11_FILL_SOLID;
        raster.CullMode=D3D11_CULL_NONE;
        raster.DepthClipEnable=TRUE;
        raster.MultisampleEnable=TRUE;
        ComPtr<ID3D11RasterizerState> rs;
        check(device->CreateRasterizerState(&raster,&rs));
        ctx->RSSetState(rs.Get());
        D3D11_BLEND_DESC bs{};
        bs.RenderTarget[0]={TRUE,D3D11_BLEND_SRC_ALPHA,D3D11_BLEND_INV_SRC_ALPHA,D3D11_BLEND_OP_ADD,
                            D3D11_BLEND_ONE,D3D11_BLEND_INV_SRC_ALPHA,D3D11_BLEND_OP_ADD,D3D11_COLOR_WRITE_ENABLE_ALL};
        check(device->CreateBlendState(&bs,&blend));
        D3D11_SAMPLER_DESC samp{};
        samp.Filter=D3D11_FILTER_ANISOTROPIC;
        samp.AddressU=samp.AddressV=samp.AddressW=D3D11_TEXTURE_ADDRESS_WRAP;
        samp.MaxLOD=D3D11_FLOAT32_MAX; samp.MaxAnisotropy=8;
        samp.ComparisonFunc=D3D11_COMPARISON_NEVER;
        ComPtr<ID3D11SamplerState> sampler;
        check(device->CreateSamplerState(&samp,&sampler));
        ctx->PSSetSamplers(0,1,sampler.GetAddressOf());
        maps.resize(mesh.parts.size());
        for(size_t i=0;i<mesh.parts.size();i++) for(int j=0;j<3;j++) {
            auto& m=mesh.parts[i].maps[j];
            unsigned blank=j==1?0xff8080ffu:0xffffffffu;
            D3D11_TEXTURE2D_DESC d={std::max(1u,m.w),std::max(1u,m.h),0,1,DXGI_FORMAT_B8G8R8A8_UNORM,{1,0},
                D3D11_USAGE_DEFAULT,D3D11_BIND_RENDER_TARGET|D3D11_BIND_SHADER_RESOURCE,0,D3D11_RESOURCE_MISC_GENERATE_MIPS};
            auto img=texture(d);
            ctx->UpdateSubresource(img.Get(),0,nullptr,m.w?(const void*)m.bgra:&blank,d.Width*4,0);
            m.bgra=nullptr;
            check(device->CreateShaderResourceView(img.Get(),nullptr,&maps[i][j]));
            ctx->GenerateMips(maps[i][j].Get());
        }
    }

    void render(const Point* points, View view,unsigned w,unsigned h,uint8_t* pixels,Shadow shadow={}) {
        resize(w,h);
        ctx->UpdateSubresource(coords.Get(),0,nullptr,points,0,0);
        float clear[4]={};
        ctx->ClearRenderTargetView(target.Get(),clear);
        ctx->ClearDepthStencilView(depth.Get(),D3D11_CLEAR_DEPTH,1,0);
        if(shadow.opacity>0) {
            // Draw the actual animated silhouette behind the body. A single
            // flat pass prevents overlapping limbs from stacking opacity.
            FrameData plane={view,{shadow.dx,shadow.dy,shadow.floor,shadow.opacity},{0,0,0,-1}};
            ctx->UpdateSubresource(constants.Get(),0,nullptr,&plane,0,0);
            ctx->OMSetBlendState(nullptr,nullptr,~0u);
            for(size_t i=0;i<mesh.parts.size();i++) {
                auto& p=mesh.parts[i];
                if(p.surface[3]==2) continue;
                ID3D11ShaderResourceView* base=maps[i][0].Get();
                ctx->PSSetShaderResources(0,1,&base);
                ctx->DrawIndexed(p.count,p.first,0);
            }
        }
        for(size_t i=0;i<mesh.parts.size();i++) {
            auto& p=mesh.parts[i];
            FrameData frame={view};
            memcpy(frame.tint,p.tint,sizeof(p.tint));
            memcpy(frame.surface,p.surface,sizeof(p.surface));
            ctx->UpdateSubresource(constants.Get(),0,nullptr,&frame,0,0);
            ID3D11ShaderResourceView* srv[]={maps[i][0].Get(),maps[i][1].Get(),maps[i][2].Get()};
            ctx->PSSetShaderResources(0,3,srv);
            ctx->OMSetBlendState(p.surface[3]==2?blend.Get():nullptr,nullptr,~0u);
            ctx->DrawIndexed(p.count,p.first,0);
        }
        ctx->ResolveSubresource(resolved.Get(),0,color.Get(),0,format);
        D3D11_BOX region{0,0,0,w,h,1};
        ctx->CopySubresourceRegion(download.Get(),0,0,0,0,resolved.Get(),0,&region);
        D3D11_MAPPED_SUBRESOURCE mapped{};
        check(ctx->Map(download.Get(),0,D3D11_MAP_READ,0,&mapped));
        for(unsigned row=0;row<h;row++)
            memcpy(pixels+row*w*4,(uint8_t*)mapped.pData+row*mapped.RowPitch,w*4);
        ctx->Unmap(download.Get(),0);
    }
};
} // namespace lucia
