#pragma once
#include "rig.h"

namespace lucia {
// Game coordinates are Z-up. Gameplay camera rotations are in radians, FOV
// in vertical degrees. Keep the viewport aspect out of the script callback.
struct Camera {
    Vec pos,right,up,forward;
    float focal;
    static Camera make(Vec pos,Vec angles,float degrees) {
        require(pos.length()<1000 && angles.length()<32 && degrees>1 && degrees<175);
        float pitch=angles.x, roll=angles.y, yaw=angles.z;
        Vec f={-sinf(yaw)*cosf(pitch),cosf(yaw)*cosf(pitch),sinf(pitch)};
        Vec r={cosf(yaw),sinf(yaw),0};
        r=r*cosf(roll)+f.cross(r)*sinf(roll);
        return {pos,r,r.cross(f),f,.5f/tanf(degrees*.00872664626f)};
    }
};
// Filter alternating errors in the pelvis relative to the rendered camera.
// Steady travel, intentional pans, cuts and on-foot poses stay unfiltered.
struct SeatCamera {
    Vec older{},previous{},lastDrawn{};
    Camera last{};
    unsigned count=0;
    bool update(Camera& c,bool seated,Vec origin={},Vec drawn={}) {
        if(!seated) {count=0;lastDrawn={};return false;}
        auto relative=[&](Vec p){return Vec{p.dot(c.right),p.dot(c.up),p.dot(c.forward)};};
        Vec local=relative(c.pos);
        if(count && (last.forward.dot(c.forward)<.992f || last.up.dot(c.up)<.992f ||
                     fabsf(last.focal-c.focal)>.035f || (local-previous).length()>1.4f)) count=0;
        // All joints use the same simulation pose. Correct its translation
        // only if a fresh rendered pelvis agrees with the previous seat in
        // camera space. Ignore frozen bone data and unrelated camera cuts.
        bool aligned=false;
        Vec delta=drawn-origin;
        if(count && drawn.length()>0 && lastDrawn.length()>0 && (drawn-lastDrawn).length()>.001f &&
           delta.length()<1.4f) {
            Vec candidate=relative(c.pos-delta);
            float error=(candidate-previous).length();
            if(error<.18f && error+.02f<(local-previous).length()) {
                local=candidate;
                c.pos=c.pos-delta;
                aligned=true;
            }
        }
        lastDrawn=drawn;
        if(count>=2) {
            Vec a=previous-older,b=local-previous;
            if(a.dot(b)<0 && (local-older).length()<.7f*(a.length()+b.length())) {
                auto smoothed=(older+previous*2+local)*.25f;
                c.pos=c.right*smoothed.x+c.up*smoothed.y+c.forward*smoothed.z;
            }
        }
        older=previous; previous=local; last=c;
        count=std::min(2u,count+1);
        return aligned;
    }
};
struct Rect {
    float x0=1,y0=1,x1=0,y1=0;
    float width() const { return x1-x0; }
    float height() const { return y1-y0; }
    void include(const Camera& c,float aspect,Vec pos) {
        Vec v=pos-c.pos;
        float z=c.forward.dot(v);
        if(z<=.04f) {
            // A triangle can straddle the near plane. Let the rasterizer clip it.
            *this={0,0,1,1};
            return;
        }
        float x=.5f+c.right.dot(v)*c.focal/(aspect*z);
        float y=.5f-c.up.dot(v)*c.focal/z;
        x0=std::min(x,x0); x1=std::max(x,x1);
        y0=std::min(y,y0); y1=std::max(y,y1);
    }
    void crop(float w,float h) {
        x0=std::max(0.f,floorf(x0*w-3)/w); y0=std::max(0.f,floorf(y0*h-3)/h);
        x1=std::min(1.f,ceilf(x1*w+3)/w); y1=std::min(1.f,ceilf(y1*h+3)/h);
        require(width()*w>6 && height()*h>6);
    }
    View view(const Camera& c,float aspect) const {
        auto row=[&](Vec axis) {return Row{axis,-axis.dot(c.pos)};};
        Vec x=c.right*(2*c.focal/aspect)+c.forward*(1-x0-x1);
        Vec y=c.up*(2*c.focal)+c.forward*(y0+y1-1);
        return {row(x*(1/width())),row(y*(1/height())),row(c.forward),{{},-.02f},
                {c.right},{c.up},{c.forward*-1}};
    }
};
} // namespace lucia
