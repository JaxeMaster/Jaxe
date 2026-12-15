cbuffer Params : register(b0) {
    uint argByte; uint headerByte; uint heapBytes; uint firstGroup;
    uint reserved0; uint reserved1;
}
StructuredBuffer<uint> src : register(t0);
RWStructuredBuffer<uint> dest : register(u0);
// One diagnostic lane per group. Never read an invalid candidate pointer.
[numthreads(64,1,1)]
void main(uint lane : SV_GroupIndex) {
    uint outAt = lane * 8;
    [unroll] for (uint j=0;j<8;j++) dest[outAt+j]=0;
    uint a=argByte>>2;
    if (lane>=src[a] || src[a+1]==0 || src[a+2]==0) return;
    uint base=src[headerByte>>2];
    dest[outAt]=1;
    dest[outAt+1]=base;
    if ((base&3)!=0 || base>heapBytes-24) return;
    uint maxGroup=(heapBytes-24-base)/24;
    if (firstGroup>maxGroup || lane>maxGroup-firstGroup) return;
    uint pos=base+24*(firstGroup+lane);
    dest[outAt]=2;
    dest[outAt+1]=pos;
    [unroll] for (uint k=0;k<6;k++) dest[outAt+2+k]=src[(pos>>2)+k];
}
