#pragma once
#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <vector>

namespace lucia {
inline void require(bool ok) {
    if (!ok) throw "Invalid character data or rendering failure";
}
struct Vec {
    float x,y,z;
    Vec operator+(Vec b) const { return {x+b.x,y+b.y,z+b.z}; }
    Vec operator-(Vec b) const { return {x-b.x,y-b.y,z-b.z}; }
    Vec operator*(float s) const { return {x*s,y*s,z*s}; }
    float dot(Vec b) const { return x*b.x+y*b.y+z*b.z; }
    float length() const { return sqrtf(dot(*this)); }
    Vec unit() const { float l=length(); require(l>1e-6f && l<1e6f); return *this*(1/l); }
    Vec cross(Vec b) const { return {y*b.z-z*b.y,z*b.x-x*b.z,x*b.y-y*b.x}; }
};
struct Row { Vec axis; float offset; };
struct View {
    Row horizontal, vertical, perspective, depth;
    Row right, up, eye;
};
using Pose=std::array<Vec,15>;
using Fingers=std::array<Vec,14>;
struct Hands { unsigned mask=0; Fingers side[2]{}; };
struct Point { Vec pos, normal; };
struct Vertex {
    Point rest;
    float u,v;
    uint8_t joints[8], weights[8];
};
static_assert(sizeof(Vertex)==48);
struct Data {
    const uint8_t* src;
    size_t left;
    const uint8_t* take(size_t amount) {
        require(left>=amount);
        auto p=src;
        src+=amount; left-=amount;
        return p;
    }
    template<class T> T read() {
        T t;
        memcpy(&t,take(sizeof(T)),sizeof(T));
        return t;
    }
};
struct Image { unsigned w,h; const uint8_t* bgra; };
struct Part {
    unsigned first,count;
    float tint[4], surface[4];
    Image maps[3];
};
struct Mesh {
    Pose rest;
    Hands hands;
    std::vector<Part> parts;
    std::vector<Vertex> vertices;
    std::vector<unsigned> indices;
    // The launcher has already validated and decoded the source. Validate the
    // persistent stream again before any allocations or draw submissions.
    void parse(Data d) {
        require(d.left<=256u<<20);
        const auto* magic=d.take(8);
        bool extended=memcmp(magic,"JAXERIG3",8)==0;
        require(extended || memcmp(magic,"JAXERIG2",8)==0);
        rest=d.read<Pose>();
        for(Vec a:rest) require(a.length()<1.e6f);
        if(extended) {
            hands.mask=d.read<unsigned>();
            require(hands.mask>0 && hands.mask<=3);
            for(int i=0;i<2;i++) if(hands.mask&(1u<<i)) {
                hands.side[i]=d.read<Fingers>();
                for(Vec a:hands.side[i]) require(a.length()<1.e6f);
            }
        }
        unsigned count=d.read<unsigned>();
        require(count>0 && count<=128);
        parts.resize(count);
        for(auto& p:parts) {
            unsigned base=(unsigned)vertices.size();
            p.first=(unsigned)indices.size();
            unsigned n=d.read<unsigned>();
            p.count=d.read<unsigned>();
            require(n && n<=160000-base && p.count && p.count%3==0 && p.count<=600000-p.first);
            unsigned mode=d.read<unsigned>();
            require(mode<=3);
            for(float& channel:p.tint) channel=d.read<uint8_t>()/255.f;
            for(int i=0;i<3;i++) {
                float f=d.read<float>();
                require(f>=0 && f<=1);
                p.surface[i]=f;
            }
            p.surface[3]=(float)mode;
            for(auto& img:p.maps) {
                img.w=d.read<unsigned>(); img.h=d.read<unsigned>();
                require(img.w<=1024 && img.h<=1024 && (!img.w==!img.h));
                img.bgra=d.take(img.w*img.h*4);
            }
            vertices.resize(base+n);
            memcpy(vertices.data()+base,d.take(n*sizeof(Vertex)),n*sizeof(Vertex));
            for(unsigned i=base;i<base+n;i++) {
                auto& v=vertices[i];
                unsigned total=0;
                for(int k=0;k<8;k++) {
                    unsigned j=v.joints[k];
                    require(j<15 || (j<43 && (hands.mask&(1u<<((j-15)/14)))));
                    total+=v.weights[k];
                }
                require(total==255 && v.rest.pos.length()<1.e6f && v.rest.normal.length()<2 &&
                        fabsf(v.u)<1e6f && fabsf(v.v)<1e6f);
            }
            for(unsigned i=0;i<p.count;i++) {
                auto j=d.read<unsigned>();
                require(j<n);
                indices.push_back(base+j);
            }
        }
        require(d.left==0);
    }
};
struct Frame {
    Vec x,y,z;
    static Frame from(Vec side,Vec up) {
        Vec y=up.unit(), z=side.cross(y).unit();
        return {y.cross(z),y,z};
    }
    Vec local(Vec v) const { return {x.dot(v),y.dot(v),z.dot(v)}; }
    Vec world(Vec v) const { return x*v.x+y*v.y+z*v.z; }
};
struct Transform {
    Frame src,dst;
    Vec anchor,target;
    float stretch,scale;
    Vec point(Vec v) const {
        Vec q=src.local(v-anchor)*scale;
        q.y*=stretch;
        return target+dst.world(q);
    }
    Vec normal(Vec n) const {
        Vec q=src.local(n); q.y/=stretch;
        return dst.world(q);
    }
};

inline Vec shoulders(const Pose& p) { return (p[3]+p[6])*0.5f; }
inline Frame torso(const Pose& p) { return Frame::from(p[3]-p[6],shoulders(p)-p[0]); }
// Body and limb frames are reconstructed from joint positions. Preserve the
// source twist relative to the torso and swing each segment to its live axis.
inline Vec swing(Vec v, Vec a, Vec b, Vec fallback) {
    Vec k=a.cross(b);
    float c=a.dot(b);
    if(c<-.9999f) return fallback*(2*fallback.dot(v))-v;
    return v+k.cross(v)+k.cross(k.cross(v))*(1/(1+c));
}
// Use the palm plane to capture wrist twist. Each finger segment swings from
// that plane to its actual joint direction. Track tips with their last segment.
inline void grip(Transform& wrist,Transform* digits,const Fingers& from,const Fingers& to,bool phone=false) {
    auto palm=[](const Fingers& a,Vec base) {
        return Frame::from(a[2]-a[11],(a[2]+a[11])*.5f-base);
    };
    Frame src=palm(from,wrist.anchor), dst=palm(to,wrist.target);
    float scale=(to[2]-to[11]).length()/(from[2]-from[11]).length();
    require(scale>wrist.scale*.45f && scale<wrist.scale*1.6f);
    Transform result[14]{};
    for(int i=0;i<14;i++) {
        if(i%3==1) {
            result[i]=result[i-1];
            // The final joint has no following landmark. Long imported nails
            // otherwise extrapolate an entire extra segment into the phone.
            if(phone) {
                result[i].anchor=from[i];
                result[i].target=to[i];
                result[i].stretch=std::min(result[i].stretch,.55f);
            }
            continue;
        }
        Vec a=from[i+1]-from[i], b=to[i+1]-to[i];
        float ratio=b.length()/(a.length()*scale);
        require(ratio>.2f && ratio<3);
        Frame f=Frame::from(fabsf(a.unit().dot(src.x))<.92f ? src.x : src.z,a);
        Vec side=dst.world(src.local(f.x)), old=dst.world(src.local(f.y));
        Frame g=Frame::from(swing(side,old,b.unit(),side),b);
        result[i]={f,g,from[i],to[i],ratio,scale};
    }
    wrist={src,dst,wrist.anchor,wrist.target,1,scale};
    std::copy(result,result+14,digits);
}
inline float legLength(const Pose& p) {
    return (p[10]-p[9]).length()+(p[11]-p[10]).length()+
           (p[13]-p[12]).length()+(p[14]-p[13]).length();
}
struct Face {
    Vec neck{}, leftLip{}, rightLip{}, mouth{};
    bool hasNeck=false,hasLips=false,hasMouth=false;
    Frame rotation{};
    bool rotated=false,seated=false;
};
inline Vec limitNeck(Vec base,Vec pivot,float length) {
    Vec v=pivot-base;
    return v.length()>length ? base+v.unit()*length : pivot;
}
inline Transform headFrame(const Pose& p,const Pose& live,const Face& face,const Transform& chest) {
    auto src=chest.src, dst=chest.dst;
    Vec pivot=live[2];
    // Head is a moving pivot, not a landmark rigidly attached to the chest.
    // A neck segment already leans forward in a neutral stance.
    Vec neutral=dst.world(src.local((p[2]-shoulders(p)).unit()));
    Vec target=(pivot-shoulders(live)).unit();
    if(face.hasNeck) {
        neutral=(dst.y+dst.z*.42f).unit();
        target=(pivot-face.neck).unit();
    }
    Vec axis=(neutral*.32f+target*.68f).unit();
    auto turn=[&](Vec v){return swing(v,neutral,axis,dst.x);};
    Frame head={turn(dst.x),turn(dst.y),turn(dst.z)};
    if(face.rotated) head=face.rotation;
    Vec base=shoulders(live);
    float reach=(p[2]-shoulders(p)).length()*chest.scale*(face.seated?.87f:1.f);
    Vec contact=face.mouth;
    bool anchored=face.hasMouth;
    if(face.hasLips) {
        Vec side=face.leftLip-face.rightLip;
        if(side.dot(head.x)<0) side=side*-1;
        if(side.unit().dot(head.x)>.35f) {
            head=Frame::from(side,head.y);
            if(!anchored) {
                // The corners sit slightly behind the centre of the lips.
                contact=(face.leftLip+face.rightLip)*.5f+head.z*.011f;
                anchored=true;
            }
        }
    }
    if(anchored) {
        // Aim the mouth at the prop contact point before moving the pivot.
        // Keep the remaining correction small enough for a continuous collar.
        Vec mouth=(head.z*.67f-head.y*.13f)*((p[2]-shoulders(p)).length()*chest.scale);
        Vec offset=contact-pivot;
        if(offset.length()>.035f && fabsf(offset.length()-mouth.length())<.045f &&
           offset.unit().dot(mouth.unit())>.45f) {
            Vec candidate=contact-offset.unit()*mouth.length();
            if((candidate-base).length()>reach) {
                // Solve the two fixed lengths together. Choose the closest
                // point on the intersection of neck and mouth reach spheres.
                Vec ray=contact-base;
                float d=ray.length(),r=mouth.length();
                if(d>fabsf(reach-r) && d<reach+r) {
                    float x=(reach*reach-r*r+d*d)/(2*d);
                    Vec n=ray.unit(),centre=base+n*x;
                    Vec radial=candidate-centre;
                    radial=radial-n*radial.dot(n);
                    if(radial.length()>1e-5f)
                        candidate=centre+radial.unit()*sqrtf(std::max(0.f,reach*reach-x*x));
                }
            }
            pivot=limitNeck(base,candidate,reach);
            offset=contact-pivot;
            auto aim=[&](Vec v){return swing(v,mouth.unit(),offset.unit(),head.x);};
            head={aim(head.x),aim(head.y),aim(head.z)};
        }
    }
    // The target shoulder-to-head distance can grow sharply when crouched.
    // Keep the imported length and rotate around the base of the neck.
    pivot=limitNeck(base,pivot,reach);
    return {src,head,p[2],pivot,1,chest.scale};
}
inline void skin(const Mesh& mesh, const Pose& live, std::vector<Point>& points,const Hands& hands={},
                 const Face& face={},bool phone=false) {
    const auto& p=mesh.rest;
    Frame src=torso(p), dst=torso(live);
    // Head bob and camera angle must never resize the body or move its collar.
    float scale=legLength(live)/legLength(p);
    require(scale>1e-5f && scale<1e4f);
    Transform bones[43]{};
    float stretch=(shoulders(live)-live[0]).length()/((shoulders(p)-p[0]).length()*scale);
    require(stretch>.4f && stretch<2.2f);
    bones[0]=bones[1]={src,dst,p[0],live[0],stretch,scale};
    Vec base=shoulders(p), neck=p[2]-base;
    float height=neck.dot(src.y);
    require(height>1.e-6f);
    bones[2]=headFrame(p,live,face,bones[1]);
    for(int i=3;i<15;i++) {
        Vec a=p[i], b=live[i];
        Frame f=src,g=dst;
        float ratio=1;
        if(i%3==2) {
            if(i<9) { f=bones[i-1].src; g=bones[i-1].dst; }
        } else {
            Vec old=p[i+1]-a, now=live[i+1]-b;
            ratio=now.length()/(old.length()*scale);
            Vec axis=old.unit();
            f=Frame::from(fabsf(axis.dot(src.x))<.92f ? src.x : src.z,axis);
            Vec side=dst.world(src.local(f.x));
            Vec prev=dst.world(src.local(f.y));
            g=Frame::from(swing(side,prev,now.unit(),side),now);
        }
        require(ratio>.4f && ratio<2.2f);
        bones[i]={f,g,a,b,ratio,scale};
    }
    for(int j=0;j<2;j++) if(mesh.hands.mask&(1u<<j)) {
        auto& palm=bones[5+3*j];
        auto* digits=&bones[15+14*j];
        std::fill_n(digits,14,palm);
        if(hands.mask&(1u<<j)) {
            try { grip(palm,digits,mesh.hands.side[j],hands.side[j],phone); }
            catch(...) { /* An incomplete hand must never drop the player. */ }
        }
    }
    points.resize(mesh.vertices.size());
    const float crown=(p[2]-base).length()*scale;
    for(size_t i=0;i<points.size();i++) {
        auto& v=mesh.vertices[i];
        Point q{};
        unsigned body=0;
        auto add=[&](const Transform& t,float w) {
            q.pos=q.pos+t.point(v.rest.pos)*w;
            q.normal=q.normal+t.normal(v.rest.normal)*w;
        };
        for(int k=0;k<8;k++) if(v.weights[k]) {
            if(v.joints[k]<=2) body+=v.weights[k];
            else add(bones[v.joints[k]],v.weights[k]/255.f);
        }
        if(body) {
            // Different primitives may split the same seam between head and
            // spine. Blend by bind position so coincident vertices stay joined.
            float t=std::clamp((v.rest.pos-base).dot(src.y)/(.72f*height),0.f,1.f);
            t=t*t*(3-2*t);
            if(t<1) add(bones[1],(1-t)*(body/255.f));
            if(t>0) add(bones[2],t*(body/255.f));
            if(face.seated && t==1 && body==255) {
                // Fold surplus height above the crown, preserving the face.
                float high=(q.pos-bones[2].target).dot(dst.y)-.65f*crown;
                if(high>0) q.pos=q.pos-dst.y*(high*high/(high+.24f*crown));
            }
        }
        points[i]=q;
    }
}
} // namespace lucia
