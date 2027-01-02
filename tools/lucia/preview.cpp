#include "studio.h"
using namespace lucia;

// The launcher sends validated model data and CPU-skinned frames. No paths or
// script strings from a model are ever used to resolve shaders or dependencies.
extern "C" __declspec(dllexport) Studio* studio_open(const uint8_t* src,unsigned length) {
    try { return new Studio({src,length}); } catch(...) { return nullptr; }
}
extern "C" __declspec(dllexport) void studio_close(Studio* studio) { delete studio; }

extern "C" __declspec(dllexport) int studio_frame(
    Studio* studio,const Point* points,unsigned count,Vec centre,float angle,float span,float verticalSpan,
    unsigned width,unsigned height,uint8_t* pixels) {
    try {
        require(count==studio->mesh.vertices.size() && span>0 && verticalSpan>0 && width && height);
        Vec right={cosf(angle),0,-sinf(angle)}, eye={sinf(angle),0,cosf(angle)}, up={0,1,0};
        auto row=[&](Vec axis) {return Row{axis,-centre.dot(axis)};};
        float k=2/verticalSpan;
        View view={row(right*(k*height/width)),row(up*k),{{},1},row(eye*(-0.55f/span)),{right},{up},{eye}};
        studio->render(points,view,width,height,pixels);
        // MSAA resolve returns premultiplied RGBA. WPF expects premultiplied BGRA.
        for(unsigned i=0;i<width*height*4;i+=4) std::swap(pixels[i],pixels[i+2]);
        return 1;
    } catch(...) { return 0; }
}
