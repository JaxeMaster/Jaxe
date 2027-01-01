// Shared by the launcher preview and the experimental VISE canvas.
// Coordinates are relative to the model centre or the player's pelvis.
cbuffer Frame : register(b0) {
    float4 horizontal, vertical, perspective, depth;
    float4 right, up, eye;
    float4 tint, surface; // roughness, metallic, alpha cutoff, mode
#ifdef SCENE_DEPTH
    float2 inverseViewport;
    float phoneView, unused;
    float4 hits[4];
#endif
};
#ifdef SCENE_DEPTH
// The same frame's pre-upscale depth, from Jaxe's screen_light capture.
// The first 32 bytes describe the projection and the row pitch in bytes.
ByteAddressBuffer scene : register(t3);
float sceneDistance(float2 pixel) {
    uint4 shape=scene.Load4(0);
    uint2 xy=min(uint2(pixel*inverseViewport*shape.xy),shape.xy-1);
    float d=asfloat(scene.Load(512+xy.y*shape.z+xy.x*4));
    float2 range=asfloat(scene.Load2(16));
    if(!(d>=0 && d<=1)) return range.y;
    float t=shape.w ? 1-d : d;
    return range.x/max(1-t+t*(range.x/range.y),1e-8);
}
#endif
Texture2D baseMap : register(t0);
Texture2D normalMap : register(t1);
Texture2D orm : register(t2);
SamplerState wrapUV : register(s0);

struct Pixel {
    float4 clipPos : SV_POSITION;
    float3 pos : POSITION;
    float3 normal : NORMAL;
    float2 uv : TEXCOORD;
#ifdef SCENE_DEPTH
    float3 rest : TEXCOORD1;
#endif
};
Pixel project(float3 pos : POSITION, float3 normal : NORMAL, float2 uv : TEXCOORD
#ifdef SCENE_DEPTH
              ,float3 rest : TEXCOORD1
#endif
              ) {
    Pixel p;
    float4 v=float4(pos,1);
    if(surface.w<0) {
        v.xy+=(pos.z-tint.z)*tint.xy;
        v.z=tint.z;
    }
    float w=dot(v,perspective);
    p.clipPos=float4(dot(v,horizontal),dot(v,vertical),0.5*w+dot(v,depth),w);
    if(surface.w<0) p.clipPos.z=.99*w;
    p.pos=pos;
    p.normal=normal;
    p.uv=uv;
#ifdef SCENE_DEPTH
    p.rest=rest;
#endif
    return p;
}

float3 lamp(float3 n, float3 v, float3 l, float3 albedo, float rough, float metal, float skin) {
    float3 h=normalize(l+v);
    float nl=saturate(dot(n,l)), nv=max(0.08,dot(n,v)), nh=saturate(dot(n,h));
    float a=max(0.055,rough*rough), k=0.5*a;
    float den=1+(a*a-1)*nh*nh;
    float D=a*a/(3.14159*den*den);
    float G=0.25/((nl*(1-k)+k)*(nv*(1-k)+k));
    float3 F0=lerp(0.036,albedo,metal);
    float3 F=F0+(1-F0)*pow(1-saturate(dot(h,v)),5);
    float3 diffuse=albedo*(1-metal)*saturate((dot(n,l)+0.15)/1.15);
    // Broad secondary lobe beneath a narrower reflection from the skin surface.
    float coat=skin*(0.30*pow(nh,88)+0.052*pow(nh,12));
    return diffuse + min(2.0,(D*G*F+coat)*nl);
}

float4 shade(Pixel p, out uint coverage : SV_Coverage) : SV_TARGET {
#ifdef SCENE_DEPTH
    float worldZ=sceneDistance(p.clipPos.xy);
    // Interpolate the actual world point. SV_POSITION.w need not have the
    // reciprocal convention of the projection matrix on every backend.
    float3 receiver=p.pos;
    if(surface.w<0) {
        receiver.xy+=(p.pos.z-tint.z)*tint.xy;
        receiver.z=tint.z;
    }
    float bodyZ=dot(float4(receiver,1),perspective);
    // Keep fine foreground detail, including weapons and door frames.
    // A shadow needs an actual receiving surface near the projected foot plane.
    if(surface.w<0) clip(.14+worldZ*.025-abs(worldZ-bodyZ));
    else {
        // Keep the near screen in front of nails which nearly touch it.
        // Camera views outside the phone retain the normal edge tolerance.
        float margin=phoneView>.5 && worldZ<.85 ? -.014 : .004;
        clip(worldZ-bodyZ+margin);
    }
#endif
    if(surface.w<0) {
        coverage=15;
        clip(baseMap.Sample(wrapUV,p.uv).a-.22);
        return float4(0,0,0,tint.w);
    }
    float4 base=baseMap.Sample(wrapUV,p.uv)*tint;
    float3 m=orm.Sample(wrapUV,p.uv).rgb;
    float3 bump=normalMap.Sample(wrapUV,p.uv).rgb*2-1;
    float3 dx=ddx(p.pos), dy=ddy(p.pos);
    float2 du=ddx(p.uv), dv=ddy(p.uv);
    float3 v=eye.xyz;
    float3 n=dot(p.normal,p.normal)>0.001 ? normalize(p.normal) : normalize(cross(dy,dx));
    if(dot(n,v)<0) n=-n;
    float3 tx=cross(dy,n), ty=cross(n,dx);
    float3 t=tx*du.x+ty*dv.x, b=tx*du.y+ty*dv.y;
    float scale=rsqrt(max(1e-18,max(dot(t,t),dot(b,b))));
    n=normalize(n*max(0.36,bump.z)+scale*(bump.x*t+bump.y*b)*0.68);
    int mode=(int)surface.w;
    float opacity=1;
    coverage=15;
    if(mode==1) clip(base.a-surface.z);
    if(mode==2) { clip(base.a-0.012); opacity=base.a; }
    if(mode==3) {
        // Write depth per covered sample. Thin overlapping hair cards remain
        // visible without sorting thousands of transparent triangles.
        float a=saturate(base.a*1.52);
        coverage=a<0.08 ? 0 : a<0.28 ? 1 : a<0.52 ? 5 : a<0.78 ? 7 : 15;
    }
    float3 albedo=pow(max(0,base.rgb),2.2);
#ifdef SCENE_DEPTH
    if(hits[0].w>0 && mode!=3) {
        float stain=0;
        [unroll] for(int i=0;i<4;i++) if(hits[i].w>0) {
            float3 q=(p.rest-hits[i].xyz)/hits[i].w;
            float d=length(q);
            float grain=frac(sin(dot(floor(q*13),float3(43.1,19.7,71.9)))*1517.3);
            stain=max(stain,1-smoothstep(.22,.74,d+(grain-.5)*.4));
            if(d<1 && grain>.96) stain=max(stain,.65);
        }
        albedo=lerp(albedo,float3(.135,.002,.003)+albedo*.08,stain);
    }
#endif
    float metal=surface.y*m.b;
    float rough=clamp(surface.x*m.g,0.22,0.95);
    float skin=(1-metal)*smoothstep(0.04,0.16,base.r-base.g)*smoothstep(0.25,0.56,base.r)
               *smoothstep(-0.15,0.02,base.g-base.b);
    rough=lerp(rough,clamp(rough*0.68,0.31,0.5),skin);
    float3 key=normalize(-0.54*right.xyz+0.69*up.xyz+v);
    float3 edge=normalize(right.xyz+0.55*up.xyz-0.45*v);
    float3 fill=normalize(0.74*right.xyz+0.14*up.xyz+v);
    float rim=pow(1-saturate(dot(n,v)),3);
    float3 c=albedo*(0.31+0.11*dot(n,up.xyz))*(1-0.6*metal);
    c+=lamp(n,v,key,albedo,rough,metal,skin)*float3(1.13,1.055,0.97);
    c+=lamp(n,v,fill,albedo,rough,metal,skin)*float3(0.31,0.38,0.51);
    c+=lamp(n,v,edge,albedo,rough,metal,skin)*float3(0.49,0.67,1.05);
    c+=rim*float3(0.09,0.12,0.18)*(0.35+0.65*saturate(dot(n,edge)));
    if(mode==3) {
        float strand=pow(saturate(1-abs(dot(n,key)-0.58)),8);
        c=albedo*(0.55+0.64*saturate(dot(n,key)))+float3(0.13,0.052,0.16)*strand+rim*0.07;
    }
    // A soft shoulder preserves bright highlights in an SDR launcher window.
    c=c*(1+0.29*c)/(1+0.72*c);
    return float4(pow(saturate(c),1/2.2),opacity);
}

#ifdef SCENE_DEPTH
float4 cover(uint id : SV_VertexID) : SV_POSITION {
    return float4(id==2 ? 3 : -1,id==1 ? -3 : 1,0,1);
}
float4 composite(float4 p : SV_POSITION) : SV_TARGET {
    // The four-sample resolve has already premultiplied the silhouette.
    return baseMap.Load(int3(p.xy,0));
}
#endif
