// The only writable image is the first half-resolution visible glow.
// Scene color and FSR motion (current to previous render pixels) are read-only.
Texture2D<float3> scene : register(t0);
ByteAddressBuffer vectors : register(t1);
RWTexture2D<float4> bloom : register(u0);
RWStructuredBuffer<float4> cells : register(u1);
cbuffer Grid : register(b0) {
    uint width, height, phase, reset;
    uint renderW, renderH, pitch;
    float offsetX, offsetY, scaleX, scaleY;
    uint fullHeight, fsr4;
}

float luma(float3 c) { return dot(c, float3(0.2126, 0.7152, 0.0722)); }
bool inside(int2 p) { return all(p >= 0) && all(p < int2(width, height)); }
uint indexOf(int2 cell) { return 3 * (cell.y * ((width + 3) / 4) + cell.x); }
float tag(int2 p, uint kind) {
    return asfloat(0x40000000u | (kind << 26) | (uint(p.x) << 13) | uint(p.y));
}
int2 position(float code) { return int2((asuint(code) >> 13) & 8191, asuint(code) & 8191); }
uint kindOf(float code) { return (asuint(code) >> 26) & 7; }

uint colorOf(float3 c, bool core) {
    float hi = max(max(c.r, c.g), c.b);
    float lo = min(min(c.r, c.g), c.b);
    if (hi <= 0 || hi > 65504) return 0;
    if (c.r > (core ? 7 : 3) * max(c.g, c.b)) return 2;
    if (c.g > (core ? 4 : 2) * c.r && c.b > 0.12*c.g && c.b < 0.70*c.g) return 3;
    if (c.r == hi && c.g > 0.20*hi && c.g < 0.48*hi && c.b < 0.09*hi) return 4;
    if (!core) return lo >= 0.12*hi && c.g > 0.30*hi ? 1 : 0;
    bool warm = c.r == hi && c.b > 0.17*hi && c.g > 0.66*hi;
    bool neutral = lo > 0.36*hi && c.g > 0.54*hi && c.g <= 1.16*max(c.r,c.b);
    return warm || neutral ? 1 : 0;
}

float2 motion(int2 p) {
    uint v = vectors.Load(4 * (p.y * pitch + p.x));
    return float2(f16tof32(v & 65535), f16tof32(v >> 16));
}

// Reject mixed motion at the onset of an occlusion. The median resists
// isolated unreliable vectors without treating the background as the bulb.
float2 median3(float2 a, float2 b, float2 c) { return max(min(a,b), min(max(a,b),c)); }
float2 rowMedian(int2 p) { return median3(motion(p-int2(1,0)), motion(p), motion(p+int2(1,0))); }
bool previousPosition(int2 p, out float2 previous) {
    previous = 0;
    float2 scale = float2(scaleX, scaleY);
    int2 at = int2(floor((float2(p) + 0.5)*scale + float2(offsetX, offsetY)));
    if (any(at < 3) || any(at + 3 >= int2(renderW,renderH))) return false;
    float2 v = median3(rowMedian(at-int2(0,1)), rowMedian(at), rowMedian(at+int2(0,1)));
    if (!all(abs(v) < 64)) return false;
    int disagree = 0;
    [loop] for (int j = 0; j < 49; ++j) {
        float2 delta = motion(at + int2(j % 7, j / 7) - 3) - v;
        if (!(dot(delta,delta) <= 4)) ++disagree;
        if (disagree >= 4) return false;
    }
    previous = p + v / scale;
    return all(previous >= 0) && all(previous < float2(width,height)*2);
}

// The two possible placements of the bloom grid sample different subsets
// of the same bright pixels. Estimate the ratio locally, leaving the game's
// own exposure, optical mask, color and point-spread shape intact.
float corner(int2 p) {
    float3 c = scene.Load(int3(p,0)) + scene.Load(int3(p-1,0))
             + scene.Load(int3(p-int2(0,1),0)) + scene.Load(int3(p-int2(1,0),0));
    return rcp(1.0 + (0.575/4.0) * luma(c));
}
float balance(int2 mid, float measured) {
    float2 sum = 0;
    // Each pattern has half weight on center taps and an eighth on each
    // diagonal. Shared diagonals contribute to up to four adjacent cells.
    [loop] for (int y = -7; y <= 7; ++y) {
        [loop] for (int x = -7; x <= 8; ++x) {
            int2 p = 2*mid + 1 + int2(x,y);
            float w = corner(p-1) + corner(p+1)
                    + corner(p-int2(1,-1)) + corner(p+int2(1,-1));
            int other = (x ^ y) & 1;
            float edge = (abs(y)==7 ? 0.5 : 1.0) * (abs(x-other)==7 ? 0.5 : 1.0);
            float t = abs(x-other) <= 7 ? edge * (4.0 / w - 1.0) : 0;
            sum += other ? float2(0,t) : float2(t,0);
        }
    }
    float expected = sum.x / (2*0.575);
    if (expected < 0.5*measured || expected > 2*measured) return measured;
    return measured * clamp(0.5 + 0.5 * sum.y / max(sum.x, 0.01), 0.5, 4);
}

// First word per cell holds the current local peak and predicted prior position.
float4 detect(int2 cell) {
    int2 p = cell * 8;
    float peak = 16;
    uint kind = 0;
    [loop] for (int j=0; j<64; ++j) {
        int2 q = cell*8 + int2(j%8,j/8);
        if (!inside(q/2)) continue;
        float3 c = scene.Load(int3(q,0));
        float v = luma(c);
        if (v <= peak) continue;
        uint k = colorOf(c,true);
        float h = q.y/float(fullHeight);
        if (k == 0 || (k == 1 ? (h < 0.32 || h > 0.66) : h > 0.395)) continue;
        peak = v; p = q; kind = k;
    }
    if (!kind || !inside(p/2 - 5) || !inside(p/2 + 5)) return 0;
    // Suppress broad lit surfaces, reflections and duplicate tile maxima.
    int rim = 0;
    [loop] for (int j=0; j<169; ++j) {
        int2 d = int2(j%13,j/13)-6;
        float3 c = scene.Load(int3(p+d,0));
        float v = luma(c);
        if (v < 0.08*peak) continue;
        if (max(abs(d.x),abs(d.y)) == 6) ++rim;
        if (colorOf(c,true) == kind &&
            (v>peak || (v==peak && (d.y<0 || (d.y==0 && d.x<0))))) return 0;
    }
    // When the next lens on a signal comes on, let both colors fade
    // naturally. Their glow can overlap before the old lens goes dark.
    if (kind >= 2) {
        [loop] for (int j=0; j<2*25*5; ++j) {
            int2 d = int2((j/2)%25-12, j/50-2);
            int2 q = p + ((j&1) ? d.yx : d);
            float3 c = scene.Load(int3(clamp(q,0,2*int2(width,height)-1),0));
            uint k = colorOf(c,true);
            if (luma(c) > 16 && k >= 2 && k != kind) return 0;
        }
    }
    float2 old;
    if (rim > 6) return 0;
    if (!previousPosition(p,old)) {
        if (!fsr4 || kind != 1 || peak < 128) return 0;
        return float4(tag(p,kind),p,-peak);
    }
    return float4(tag(p,kind),old,peak);
}

// Require an aligned, similarly moving counterpart to start a track.
// Histories remain independent. A turn must still change left/right intensity.
bool paired(int2 cell, float4 lamp, out float spacing) {
    spacing = 0;
    int2 p = position(lamp.x);
    uint k = kindOf(lamp.x);
    float2 speed = lamp.yz - p;
    [loop] for (int j=0; j<45*5; ++j) {
        int2 q=cell + int2(j%45-22,j/45-2);
        if (!inside(q*4)) continue;
        float4 b = cells[indexOf(q)];
        if (b.w <= 0 || kindOf(b.x)!=k) continue;
        int2 other = position(b.x);
        int2 sep = abs(other-p);
        if (sep.x < 13 || sep.x > 168 || sep.y > 2.5+0.086*sep.x) continue;
        if (any(abs(b.yz-other-speed)>float2(1.35+0.04*sep.x,1.35))) continue;
        if (max(b.w,lamp.w) > 96*min(b.w,lamp.w)) continue;
        spacing = sep.x;
        return true;
    }
    return false;
}
float4 prior(float4 lamp) {
    if (reset) return 0;
    int2 q = int2(lamp.yz)/8;
    float best = 12.25;
    float4 match = 0;
    [loop] for (int j=0; j<9; ++j) {
        int2 at = q + int2(j%3,j/3)-1;
        if (!inside(at*4)) continue;
        float4 v = cells[indexOf(at)+2];
        if (v.x == 0 || kindOf(v.x)!=kindOf(lamp.x)) continue;
        float2 diff = position(v.x) - lamp.yz;
        if (dot(diff,diff) < best) {
            best = dot(diff,diff);
            match = v;
        }
    }
    return match;
}
// When different surfaces touch the motion neighborhood, do not trust
// the vector alone. Look for both lamps at their earlier screen positions.
// Only a coherent moving pair can carry history over an unreliable vector.
bool matchPair(int2 cell, float4 lamp, out float4 history) {
    int2 mate=0;
    history = 0;
    int2 p = position(lamp.x);
    if (kindOf(lamp.x) != 1 || abs(lamp.w) < 128) return false;
    int bestSep = 169;
    [loop] for (int j=0; j<45*5; ++j) {
        int2 q=cell + int2(j%45-22,j/45-2);
        if (!inside(q*4)) continue;
        float4 b = cells[indexOf(q)];
        if (kindOf(b.x)!=1 || abs(b.w)<128) continue;
        int2 candidate = position(b.x);
        int2 dist = abs(candidate-p);
        if (dist.x<13 || dist.x>=bestSep || dist.y>2.5+0.086*dist.x) continue;
        if (max(abs(b.w),abs(lamp.w)) > 96*min(abs(b.w),abs(lamp.w))) continue;
        bestSep=dist.x;
        mate=candidate;
    }
    if (bestSep==169) return false;
    if (reset) return true;
    // At low speeds two ambiguous neighborhoods can also mean a
    // foreground object. Require independent motion from the other bulb.
    float4 partner = cells[indexOf(mate/8)];
    float2 motionB = partner.yz - mate;
    float best=1e6;
    [loop] for (int j=0; j<63; ++j) {
        int2 q=cell+int2(j%9-4,j/9-3);
        if (!inside(q*4)) continue;
        float4 a=cells[indexOf(q)+2];
        if (kindOf(a.x)!=1 || a.w<=0) continue;
        int2 d=position(a.x)-p;
        if (abs(d.x)>26 || abs(d.y)>16) continue;
        if (lamp.w<0 && dot(float2(d),float2(d))<9 &&
            (partner.w<=0 || dot(motionB,motionB)<0.25 || length(motionB-d)>2)) continue;
        int2 at=mate+d;
        [loop] for (int n=0; n<9; ++n) {
            int2 r=at/8+int2(n%3,n/3)-1;
            if (!inside(r*4) || all(q==r)) continue;
            float4 b=cells[indexOf(r)+2];
            if (kindOf(b.x)!=1 || b.w<=0) continue;
            int2 drift=position(b.x)-at;
            if (abs(drift.x)>2+0.08*bestSep || abs(drift.y)>3) continue;
            float score=dot(float2(d),float2(d))+4*dot(float2(drift),float2(drift));
            if (score<best) {
                best=score;
                history=a;
            }
        }
    }
    return true;
}


float adjustable(float3 c, uint k) {
    return colorOf(c,false)==k ? max(0,luma(c)-0.85) : 0;
}
// Second word holds filtered brightness, a second sample and signed gain.
// FSR 4 bulbs store the raw reading instead of a lagging average. The sign
// records a short grace period for a surviving lamp behind a crossing car.
float4 track(int2 cell, float4 lamp) {
    if (lamp.x == 0) return 0;
    int2 p = position(lamp.x);
    uint k = kindOf(lamp.x);
    bool recover = fsr4 && k==1;
    float4 history = prior(lamp);
    float spacing = 0;
    bool pair = lamp.w>0 && paired(cell,lamp,spacing);
    float2 delta = lamp.yz - p;
    if (recover) {
        bool search = lamp.w<0 || !pair || history.x==0 || dot(delta,delta)<0.0004;
        float4 found;
        if (search && matchPair(cell,lamp,found)) {
            pair=true;
            history=found;
            delta=position(history.x)-p;
        } else if (lamp.w<0) return 0;
    }
    // A very bright moving bulb at the side of the frame can be the
    // only one still in view. Require reliable motion to follow it alone.
    bool edge = recover && lamp.w >= (history.w < 0 ? 128 : 512) &&
        min(p.x, 2*int(width)-1-p.x) < min(168, int(width)/3);
    if (!pair && !edge && (history.x == 0 || history.w < 0)) return 0;
    float total = 0, active = 0;
    [loop] for (int j=0; j<49; ++j) {
        float3 c = bloom[p/2+int2(j%7,j/7)-3].rgb;
        total += luma(c);
        active += adjustable(c,k);
    }
    if (!(active > 2 && active >= 0.30*total && total < 64000)) return 0;
    // Do not refill a dimming, partially occluded bulb from its history.
    if (lamp.w<0 && dot(delta,delta)<9 && total < 0.5*history.y) return 0;
    float value = recover ? total : balance(p/2,total);
    float limit = recover ? 40 : 9;
    float slow = value, lag = value, gain = 1;
    // A fixed camera can still alternate bloom samples on a traffic light.
    // With no motion to confirm the match, require a pair on both frames
    // and the same colored peak at the same pixel. Never borrow a mate's glow.
    bool fixedSignal = k >= 2 && pair && history.w > 0 && all(position(history.x) == p);
    if (history.x != 0 && value > history.y/limit && value < limit*history.y &&
        (dot(delta,delta) > 0.0004 || fixedSignal)) {
        float target;
        if (recover) {
            // Use the mate for identification only. Suppress alternating
            // sampling errors with this bulb's two most recent measurements.
            // Two readings on the same side confirm an approach or turn.
            float prev = history.y;
            float2 samples = float2(history.z, value);
            float low = min(samples.x, samples.y);
            float high = max(samples.x, samples.y);
            // Tiny distant lamps can oscillate by several stops. Limit
            // an isolated spike, then advance faster when both readings
            // support the rise, even if the previous estimate is dim.
            float bright = saturate((prev - 90) / 160);
            float rise = saturate(1.6*(low/prev - 1));
            float fall = saturate(1 - high/prev);
            float rate = 0.145 + bright*(0.075 + 0.54*rise + 0.18*fall);
            float cap = max(lerp(3.2, 1.65, saturate(high/prev - 4))*prev, low*1.5);
            float mean = 0.5*(low + min(high, cap));
            // Very bright close passes need a quick release after the peak.
            float glare = saturate((prev - 440) / 800);
            // Closely spaced pairs alternate even over several frames.
            // Only accelerate as the pair resolves into separate lamps.
            float resolved = smoothstep(0.014, 0.024, spacing/float(fullHeight));
            float growth = saturate((low - 50) / 150) * saturate(3*(low/prev - 1)) * (1-glare) * resolved;
            rate = max(rate, 0.76 * (1-resolved) * saturate((prev-85)/55) *
                saturate(3*(low/prev - 1)) * (value >= history.z ? 1 : 0));
            rate = max(rate, max(0.90*growth, 0.84*glare*fall));
            float sampleNow = lerp(mean, min(cap,value), 0.70*growth);
            slow = lerp(prev, sampleNow, rate);
            target = clamp(slow, 0.06*value, 15*value);
        } else {
            slow = lerp(history.y, value, 0.18);
            lag = lerp(history.z, slow, 0.18);
            target = clamp(2*slow - lag, 0.2*value, 5*value);
        }
        gain = clamp(1 + (target-total)/active, recover ? 0.055 : 0.14, recover ? 16 : 6);
    }
    return float4(lamp.x, slow, lag, pair ? gain : -gain);
}
// A cell owns only a compact set of existing bright pixels. No two
// threads may read or update the same texel, even with overlapping lamps.
void applyGain(int2 cell, float4 tracked) {
    float gain = abs(tracked.w);
    if (tracked.x == 0 || abs(gain-1) < 0.001) return;
    uint k = kindOf(tracked.x);
    int2 center = position(tracked.x)/2;
    [loop] for (int j=0; j<49; ++j) {
        int2 p = center + int2(j%7,j/7)-3;
        bool overlap = false;
        int2 owner = p/4;
        [unroll] for (int t=0; t<9; ++t) {
            int2 q = owner + int2(t%3,t/3)-1;
            if (all(q==cell) || !inside(q*4)) continue;
            float4 other = cells[indexOf(q)];
            if (other.x == 0) continue;
            int2 nearCenter = position(other.x)/2;
            if (any(abs(nearCenter-p) > 3)) continue;
            // Multiple moving peaks within one headlight can cover the
            // same glow. Assign texels strictly by distance, skipping ties.
            if (fsr4 && k==1 && kindOf(other.x)==1 && other.w>0) {
                float4 here = cells[indexOf(cell)];
                float2 rel = (other.yz-position(other.x)) - (here.yz-position(here.x));
                float2 a = p-center, b = p-nearCenter;
                if (here.w>0 && dot(rel,rel)<4 && dot(a,a)<dot(b,b)) continue;
            }
            overlap=true;
        }
        if (overlap) continue;
        float4 c = bloom[p];
        float v = adjustable(c.rgb,k);
        if (v <= 0) continue;
        c.rgb *= min(1 + (gain-1)*v/luma(c.rgb), 64000/max(c.r,max(c.g,c.b)));
        bloom[p] = c;
    }
}

[RootSignature("RootConstants(num32BitConstants=13,b0),DescriptorTable(UAV(u0), SRV(t0)),UAV(u1),SRV(t1)")]
[numthreads(8,8,1)]
void main(uint3 id : SV_DispatchThreadID) {
    int2 cell=id.xy;
    if (!inside(cell*4)) return;
    uint i=indexOf(cell);
    if (phase==0) cells[i]=detect(cell);
    else if (phase==1) cells[i+1]=track(cell,cells[i]);
    else {
        float4 result=cells[i+1];
        cells[i+2]=result;
        applyGain(cell,result);
    }
}
